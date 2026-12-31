mod common;

use common::{plugin_command, plugins};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::Duration;

fn plugin(root: &Path, args: &[&str]) -> Output {
    plugin_command(root).args(args).output().unwrap()
}

fn success(out: Output) {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn unsupported_templates_do_not_create_directories() {
    for template in ["quickjs", "quick-js", "wasm", "theme", "theme-only"] {
        let dir = tempfile::tempdir().unwrap();
        let out = plugin(dir.path(), &["init", "hello", "--template", template]);
        assert!(!out.status.success(), "{template}");
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(error.contains("stdio") && error.contains("js"), "{error}");
        assert!(!dir.path().join("hello").exists());
    }
}

#[test]
fn unsupported_runtimes_are_rejected_before_install_or_dev_link() {
    for runtime in ["wasm", "quick-js", "theme-only", "quickjs", "theme"] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("demo")).unwrap();
        fs::write(
            root.join("demo/plugin.toml"),
            format!("id='ext.demo'\nname='Demo'\nversion='1.0.0'\nruntime='{runtime}'\n"),
        )
        .unwrap();
        for action in ["verify", "install", "dev"] {
            let out = plugin(root, &[action, "demo"]);
            let error = String::from_utf8_lossy(&out.stderr);
            assert!(!out.status.success(), "{action} accepted {runtime}");
            assert!(
                error.contains(runtime)
                    && error.contains("unsupported plugin runtime")
                    && error.contains("stdio")
                    && error.contains("node-compat"),
                "{error}"
            );
            assert!(!plugins(root).join("demo").exists());
        }
    }
}

#[test]
fn execution_approval_requires_a_fresh_review_and_can_be_withdrawn_offline() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    success(plugin(root, &["init", "hello", "--template", "js"]));
    success(plugin(root, &["dev", "hello"]));
    let review = || {
        let out = plugin(root, &["review", "ext.hello"]);
        let text = String::from_utf8(out.stdout.clone()).unwrap();
        success(out);
        text
    };
    let initial = review();
    let digest = initial
        .lines()
        .find_map(|line| line.strip_prefix("Execution digest: "))
        .unwrap();
    assert_eq!(digest.len(), 64);
    assert!(initial.contains("not approved"));
    let approve = || plugin(root, &["approve", "ext.hello", digest, "--unsandboxed"]);
    let source = plugins(root).join("hello/src/main.js");
    let original = fs::read(&source).unwrap();
    fs::write(&source, "changed").unwrap();
    assert!(!approve().status.success());
    fs::write(&source, original).unwrap();
    success(approve());
    assert!(review().contains("Execution: UNSANDBOXED"));
    let found = cast_ext_host::discover_extensions(
        &[plugins(root)],
        cast_platform::OsProfile::current_default(),
    );
    assert_eq!(found.len(), 1);
    let store = cast_ext_host::approval::ApprovalStore::in_data_dir(common::data(root));
    store.verify_execution(&found[0]).unwrap();
    success(plugin(root, &["unapprove", "ext.hello"]));
    assert!(review().contains("not approved"));
    assert!(store.verify_execution(&found[0]).is_err());
}

#[cfg(unix)]
#[test]
fn default_scaffold_runs_after_install() {
    exercise_template("stdio");
}

#[test]
fn js_and_ts_alias_run_in_aerocast_loader() {
    for template in ["js", "ts"] {
        exercise_template(template);
    }
}

fn exercise_template(template: &str) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let native = template == "stdio";
    let mut args = vec!["init", "hello"];
    if !native {
        args.extend(["--template", template]);
    }
    success(plugin(root, &args));
    success(plugin(root, &["verify", "hello"]));
    success(plugin(root, &["install", "hello"]));
    let installed = plugins(root).join("hello");
    let manifest = cast_plugin_api::PluginManifest::from_toml_str(
        &fs::read_to_string(installed.join("plugin.toml")).unwrap(),
    )
    .unwrap();
    assert_eq!(manifest.commands[0].id, "main");
    assert_eq!(
        manifest.commands[0].mode,
        cast_plugin_api::CommandMode::NoView
    );
    let mut cmd = if native {
        assert_eq!(manifest.runtime, cast_plugin_api::PluginRuntimeKind::Stdio);
        Command::new(installed.join("bin/main"))
    } else {
        assert_eq!(
            manifest.runtime,
            cast_plugin_api::PluginRuntimeKind::NodeCompat
        );
        assert!(installed.join("src/main.js").is_file());
        let mut node = Command::new("node");
        node.arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../cast-ext-host/runtime/loader.mjs"))
            .env("AEROCAST_EXT_ROOT", &installed)
            .env("AEROCAST_COMMAND_MODES", r#"{"main":"no-view"}"#);
        node
    };
    let mut child = cmd
        .current_dir(installed)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let stdin = child.stdin.as_mut().unwrap();
    stdin
        .write_all(
            br#"{"method":"init","plugin_id":"ext.hello","preferences":{},"capabilities":[]}
{"method":"invoke_command","session_id":1,"command_id":"main","arguments":{}}
"#,
        )
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().take(2) {
            let _ = tx.send(line.unwrap());
        }
    });
    let frames: Vec<_> = (0..2)
        .map_while(|_| rx.recv_timeout(Duration::from_secs(5)).ok())
        .collect();
    let _ = child.kill();
    child.wait().unwrap();
    assert_eq!(frames.len(), 2, "{frames:?}");
    assert!(matches!(
        serde_json::from_str(&frames[0]).unwrap(),
        cast_protocol::PluginRpcToHost::ShowHud(_)
    ));
    assert!(matches!(
        serde_json::from_str(&frames[1]).unwrap(),
        cast_protocol::PluginRpcToHost::CommandComplete
    ));
}
