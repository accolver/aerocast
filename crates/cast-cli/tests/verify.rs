use std::process::Command;

#[cfg(target_os = "linux")]
#[test]
fn offline_removal_forgets_plugin_data() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    let plugin = root.join(".config/aerocast/plugins/demo");
    std::fs::create_dir_all(&plugin).unwrap();
    std::fs::write(
        plugin.join("plugin.toml"),
        "id='ext.demo'\nname='Demo'\nversion='1.0.0'\nruntime='stdio'\n",
    )
    .unwrap();
    let store = cast_storage::Store::open(&root.join("aerocast/store.db")).unwrap();
    store
        .ext_storage_set("ext.demo", "saved", "old", false, 1)
        .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_aerocast"))
        .env("HOME", root)
        .env("XDG_DATA_HOME", root)
        .env("AEROCAST_SOCKET", root.join("absent"))
        .args(["plugin", "remove", "ext.demo"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!plugin.exists());
    assert_eq!(store.ext_storage_get("ext.demo", "saved").unwrap(), None);
}

#[cfg(unix)]
#[test]
fn inspect_returns_only_the_requested_plugin() {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixListener;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cli.sock");
    let server = UnixListener::bind(&path).unwrap();
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = server.accept().unwrap();
        let mut version = [0; 4];
        stream.read_exact(&mut version).unwrap();
        stream.write_all(&0u32.to_le_bytes()).unwrap();
        let _: cast_protocol::IpcRequest =
            cast_ipc::read_json_frame_sync(&mut stream, 4096).unwrap();
        let response = cast_protocol::IpcResponse::Ok {
            message: None,
            data: Some(serde_json::json!([{"id":"ext.other"},{"id":"ext.demo"}])),
        };
        stream
            .write_all(&cast_ipc::encode_json_frame(&response, 4096).unwrap())
            .unwrap();
    });
    let out = Command::new(env!("CARGO_BIN_EXE_aerocast"))
        .env("AEROCAST_SOCKET", path)
        .args(["plugin", "inspect", "ext.demo"])
        .output()
        .unwrap();
    handle.join().unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(
        stdout.contains("ext.demo") && !stdout.contains("ext.other"),
        "{stdout}"
    );
}

#[test]
fn verify_rejects_reserved_id() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plugin.toml");
    std::fs::write(
        &path,
        "id='builtin.example'\nname='Demo'\nversion='1.0.0'\nruntime='stdio'\n",
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_aerocast"))
        .args(["plugin", "verify"])
        .arg(&path)
        .output()
        .unwrap();
    std::fs::remove_file(path).unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("INVALID manifest"));
}

#[test]
fn daemon_commands_never_silently_ignore_a_config_override() {
    let out = Command::new(env!("CARGO_BIN_EXE_aerocast"))
        .env("AEROCAST_SOCKET", "/does/not/exist")
        .args(["--config", "/alternate.toml", "reload-config"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("AEROCAST_CONFIG"));
}
