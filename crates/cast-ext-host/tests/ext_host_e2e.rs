#![forbid(unsafe_code)]

//! End-to-end integration tests running real `.tsx` Raycast extensions through `ExtensionHost`
//! over Node/Bun with a mocked `HostBridge`.

use cast_ext_host::approval::{ApprovalStore, ExecutionMode, PackageReview};
use cast_ext_host::{
    AppInfo, ConfirmAlertRequest, DiscoveredExtension, ExtensionEvent, ExtensionHost,
    ExtensionHostConfig, HostBridge, LaunchCommandRequest, NodeCompatRuntimeHost,
    discover_extensions,
};
use cast_platform::OsProfile;
use cast_plugin_api::{CapabilitySet, PluginId, PluginRuntimeHost};
use cast_protocol::{FrameId, QueryGen, SessionId, ToastStyle, ViewNode};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tempfile::TempDir;
use tokio::sync::mpsc;

#[derive(Default)]
struct MockBridgeState {
    clipboard: Option<String>,
    clipboard_concealed: bool,
    pasted: Vec<String>,
    storage: BTreeMap<(String, String), (String, bool)>,
    opened: Vec<(String, Option<String>)>,
    trashed: Vec<PathBuf>,
    launched: Vec<LaunchCommandRequest>,
    confirm_result: bool,
}

#[derive(Default)]
struct MockBridge {
    state: Mutex<MockBridgeState>,
}

impl MockBridge {
    fn clipboard(&self) -> Option<String> {
        self.state.lock().unwrap().clipboard.clone()
    }

    fn storage_value(&self, plugin_id: &str, key: &str) -> Option<String> {
        self.state
            .lock()
            .unwrap()
            .storage
            .get(&(plugin_id.to_string(), key.to_string()))
            .map(|(v, _)| v.clone())
    }
}

impl HostBridge for MockBridge {
    fn clipboard_read(&self) -> Result<Option<String>, String> {
        Ok(self.state.lock().unwrap().clipboard.clone())
    }

    fn clipboard_write(&self, text: &str, concealed: bool) -> Result<(), String> {
        let mut s = self.state.lock().unwrap();
        s.clipboard = Some(text.to_string());
        s.clipboard_concealed = concealed;
        Ok(())
    }

    fn clipboard_paste(&self, text: &str) -> Result<(), String> {
        self.state.lock().unwrap().pasted.push(text.to_string());
        Ok(())
    }

    fn storage_get(&self, plugin_id: &PluginId, key: &str) -> Result<Option<String>, String> {
        Ok(self
            .state
            .lock()
            .unwrap()
            .storage
            .get(&(plugin_id.as_str().to_string(), key.to_string()))
            .map(|(v, _)| v.clone()))
    }

    fn storage_set(
        &self,
        plugin_id: &PluginId,
        key: &str,
        value: &str,
        is_secret: bool,
    ) -> Result<(), String> {
        self.state.lock().unwrap().storage.insert(
            (plugin_id.as_str().to_string(), key.to_string()),
            (value.to_string(), is_secret),
        );
        Ok(())
    }

    fn storage_remove(&self, plugin_id: &PluginId, key: &str) -> Result<(), String> {
        self.state
            .lock()
            .unwrap()
            .storage
            .remove(&(plugin_id.as_str().to_string(), key.to_string()));
        Ok(())
    }

    fn storage_clear(&self, plugin_id: &PluginId) -> Result<(), String> {
        self.state
            .lock()
            .unwrap()
            .storage
            .retain(|(p, _), _| p != plugin_id.as_str());
        Ok(())
    }

    fn storage_all(&self, plugin_id: &PluginId) -> Result<BTreeMap<String, String>, String> {
        Ok(self
            .state
            .lock()
            .unwrap()
            .storage
            .iter()
            .filter(|((p, _), _)| p == plugin_id.as_str())
            .map(|((_, k), (v, _))| (k.clone(), v.clone()))
            .collect())
    }

    fn open_target(&self, target: &str, application: Option<&str>) -> Result<(), String> {
        self.state
            .lock()
            .unwrap()
            .opened
            .push((target.to_string(), application.map(ToString::to_string)));
        Ok(())
    }

    fn trash_paths(&self, paths: &[PathBuf]) -> Result<(), String> {
        self.state.lock().unwrap().trashed.extend_from_slice(paths);
        Ok(())
    }

    fn selected_text(&self) -> Result<String, String> {
        Ok("selected".to_string())
    }

    fn selected_finder_items(&self) -> Result<Vec<PathBuf>, String> {
        Ok(vec![PathBuf::from("/tmp/sample.txt")])
    }

    fn frontmost_app(&self) -> Result<Option<AppInfo>, String> {
        Ok(Some(AppInfo {
            name: "Terminal".to_string(),
            path: "/usr/bin/terminal".to_string(),
            bundle_id: None,
        }))
    }

    fn applications(&self) -> Result<Vec<AppInfo>, String> {
        Ok(vec![AppInfo {
            name: "Terminal".to_string(),
            path: "/usr/bin/terminal".to_string(),
            bundle_id: None,
        }])
    }

    fn launch_command(&self, req: LaunchCommandRequest) -> Result<(), String> {
        self.state.lock().unwrap().launched.push(req);
        Ok(())
    }

    fn confirm_alert(&self, _req: ConfirmAlertRequest) -> Result<bool, String> {
        Ok(self.state.lock().unwrap().confirm_result)
    }
}

fn write_raycast_ext(
    base: &std::path::Path,
    name: &str,
    cmd_id: &str,
    mode: &str,
    tsx: &str,
) -> DiscoveredExtension {
    let ext_dir = base.join(name);
    fs::create_dir_all(ext_dir.join("src")).unwrap();
    fs::write(
        ext_dir.join("package.json"),
        serde_json::json!({
            "name": name,
            "title": name,
            "version": "1.0.0",
            "commands": [{ "name": cmd_id, "title": cmd_id, "mode": mode }]
        })
        .to_string(),
    )
    .unwrap();
    fs::write(ext_dir.join(format!("src/{cmd_id}.tsx")), tsx).unwrap();

    let mut exts = discover_extensions(&[base.to_path_buf()], OsProfile::current_default());
    exts.retain(|e| e.manifest.id.as_str() == format!("ext.{name}"));
    exts.pop().expect("extension should be discovered")
}

async fn recv_matching<F>(
    rx: &mut mpsc::Receiver<ExtensionEvent>,
    mut predicate: F,
) -> ExtensionEvent
where
    F: FnMut(&ExtensionEvent) -> bool,
{
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut seen = Vec::new();
    loop {
        let rem = deadline.saturating_duration_since(tokio::time::Instant::now());
        if rem.is_zero() {
            panic!("timed out waiting for expected ExtensionEvent; seen: {seen:?}");
        }
        match tokio::time::timeout(rem, rx.recv()).await {
            Ok(Some(evt)) => {
                if predicate(&evt) {
                    return evt;
                }
                seen.push(evt);
            }
            Ok(None) => panic!("event channel closed unexpectedly; seen: {seen:?}"),
            Err(_) => panic!("timed out waiting for expected ExtensionEvent; seen: {seen:?}"),
        }
    }
}

#[tokio::test]
async fn default_host_denies_local_code_before_preparing_workers() {
    let tmp = TempDir::new().unwrap();
    let mut ext = write_raycast_ext(tmp.path(), "denied", "run", "view", "");
    let cfg = ExtensionHostConfig::new(tmp.path().join("cache"), tmp.path().join("support"));
    let (mut host, _rx) = ExtensionHost::new(cfg, Arc::new(MockBridge::default()));
    for kind in [
        cast_plugin_api::PluginRuntimeKind::NodeCompat,
        cast_plugin_api::PluginRuntimeKind::Stdio,
        cast_plugin_api::PluginRuntimeKind::QuickJs,
    ] {
        ext.manifest.runtime = kind;
        assert!(
            host.spawn_extension(&ext, BTreeMap::new(), CapabilitySet::default())
                .await
                .is_err()
        );
        assert!(!tmp.path().join("support").exists());
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn stdio_uses_requested_binary_and_guest_noise_cannot_extend_deadlines() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().join("native");
    fs::create_dir(&dir).unwrap();
    fs::write(
        dir.join("plugin.toml"),
        r#"
id="ext.native"
name="Native"
version="1.0.0"
runtime="stdio"
[[commands]]
id="first"
title="First"
mode="view"
[[commands]]
id="second"
title="Second"
mode="view"
"#,
    )
    .unwrap();
    let ext = discover_extensions(&[tmp.path().into()], OsProfile::current_default())
        .pop()
        .unwrap();
    fs::create_dir(ext.root_dir.join("bin")).unwrap();
    for cmd in ["first", "second"] {
        let path = ext.root_dir.join("bin").join(cmd);
        fs::write(
            &path,
            format!("#!/bin/sh\necho {cmd} > \"$AEROCAST_SUPPORT_PATH/selected\"\nwhile :; do echo; sleep 0.05; done\n"),
        )
        .unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    for (idle, command) in [(500, 5000), (5000, 500)] {
        let mut cfg =
            ExtensionHostConfig::new(tmp.path().join("cache"), tmp.path().join("support"));
        cfg.approvals = Some(approve(&tmp, &ext, ExecutionMode::Unsandboxed));
        cfg.max_idle = Duration::from_millis(idle);
        cfg.command_timeout = Duration::from_millis(command);
        let (mut host, mut rx) = ExtensionHost::new(cfg, Arc::new(MockBridge::default()));
        for cmd in ["first", "second"] {
            host.invoke_command(
                &ext,
                SessionId(1),
                cmd,
                BTreeMap::new(),
                None,
                None,
                BTreeMap::new(),
                CapabilitySet::default(),
            )
            .await
            .unwrap();
            let marker = tmp.path().join("support/ext.native/selected");
            tokio::time::timeout(Duration::from_secs(1), async {
                while fs::read_to_string(&marker).unwrap_or_default().trim() != cmd {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            fs::remove_file(marker).unwrap();
        }
        tokio::time::timeout(
            Duration::from_secs(2),
            recv_matching(&mut rx, |ev| matches!(ev, ExtensionEvent::Exited { .. })),
        )
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn trusted_local_still_rejects_unsupported_runtimes_and_invalid_budgets() {
    let tmp = TempDir::new().unwrap();
    let mut ext = write_raycast_ext(tmp.path(), "policy", "run", "view", "");
    let mut cfg = ExtensionHostConfig::new(tmp.path().join("cache"), tmp.path().join("support"));
    cfg.approvals = Some(approve(&tmp, &ext, ExecutionMode::Unsandboxed));
    cfg.memory_limit_mb = 1025;
    let (mut host, _rx) = ExtensionHost::new(cfg, Arc::new(MockBridge::default()));
    assert!(matches!(
        host.spawn_extension(&ext, BTreeMap::new(), CapabilitySet::default())
            .await,
        Err(cast_ext_host::HostError::InvalidPolicy)
    ));
    ext.manifest.runtime = cast_plugin_api::PluginRuntimeKind::QuickJs;
    assert!(matches!(
        host.spawn_extension(&ext, BTreeMap::new(), CapabilitySet::default())
            .await,
        Err(cast_ext_host::HostError::UnsupportedRuntime(_))
    ));
}

fn approve(tmp: &TempDir, ext: &DiscoveredExtension, mode: ExecutionMode) -> ApprovalStore {
    let store = ApprovalStore::in_data_dir(tmp.path().into());
    let package = PackageReview::read(&ext.root_dir, ext.manifest.id.as_str()).unwrap();
    store.approve(&package, package.digest(), mode).unwrap();
    store
}

#[tokio::test]
async fn execution_approval_is_per_package_and_rechecked_on_reuse_and_revocation() {
    let tmp = TempDir::new().unwrap();
    let ext = write_raycast_ext(tmp.path(), "first", "run", "view", "");
    let other = write_raycast_ext(tmp.path(), "second", "run", "view", "");
    let store = approve(&tmp, &ext, ExecutionMode::Unsandboxed);
    let mut cfg = ExtensionHostConfig::new(tmp.path().join("cache"), tmp.path().join("support"));
    cfg.approvals = Some(store.clone());
    let (mut host, mut rx) = ExtensionHost::new(cfg, Arc::new(MockBridge::default()));
    let caps = CapabilitySet::default();
    assert!(matches!(
        host.spawn_extension(&other, BTreeMap::new(), caps.clone())
            .await,
        Err(cast_ext_host::HostError::ExecutionDenied(..))
    ));
    assert!(!tmp.path().join("support").exists());

    let dependency = ext.root_dir.join("src/helper.js");
    fs::write(&dependency, "export const name = 'changed';").unwrap();
    assert!(matches!(
        host.spawn_extension(&ext, BTreeMap::new(), caps.clone())
            .await,
        Err(cast_ext_host::HostError::ExecutionDenied(..))
    ));
    fs::remove_file(&dependency).unwrap();
    assert!(
        NodeCompatRuntimeHost::default().is_available(),
        "install Node.js on PATH"
    );
    host.spawn_extension(&ext, BTreeMap::new(), caps.clone())
        .await
        .unwrap();
    assert!(host.worker_pid(&ext.manifest.id).is_some());
    fs::write(&dependency, "changed").unwrap();
    assert!(matches!(
        host.spawn_extension(&ext, BTreeMap::new(), caps.clone())
            .await,
        Err(cast_ext_host::HostError::ExecutionDenied(..))
    ));
    assert!(host.worker_pid(&ext.manifest.id).is_none());
    fs::remove_file(dependency).unwrap();
    host.spawn_extension(&ext, BTreeMap::new(), caps.clone())
        .await
        .unwrap();
    store.revoke(ext.manifest.id.as_str()).unwrap();
    recv_matching(
        &mut rx,
        |evt| matches!(evt, ExtensionEvent::Error { message, .. } if message.contains("revoked")),
    )
    .await;
    assert!(matches!(
        host.spawn_extension(&ext, BTreeMap::new(), caps).await,
        Err(cast_ext_host::HostError::ExecutionDenied(..))
    ));
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "requires /usr/bin/bwrap, unprivileged user namespaces and Node"]
async fn isolated_node_cannot_access_host_files_or_host_network() {
    let tmp = TempDir::new().unwrap();
    let sentinel = tmp.path().join("host-only");
    fs::write(&sentinel, "host-only").unwrap();
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let ext = write_raycast_ext(
        tmp.path(),
        "isolated",
        "run",
        "no-view",
        r#"
        import { LocalStorage } from "@raycast/api";
        import fs from "node:fs";
        import net from "node:net";
        export default async function Command({ arguments: args }) {
          if (fs.existsSync(args.sentinel)) throw Error("host file visible");
          let wrote = false;
          try { fs.writeFileSync("/extension/escape", "test"); wrote = true; } catch {}
          if (wrote) throw Error("package writable");
          fs.writeFileSync("/tmp/support/output", "ephemeral");
          await new Promise((resolve, reject) => {
            const socket = net.connect(Number(args.port), "127.0.0.1");
            socket.once("error", resolve);
            socket.once("connect", () => reject(Error("host network accessible")));
          });
          await LocalStorage.setItem("probe", "ok");
        }
    "#,
    );
    let mut cfg = ExtensionHostConfig::new(tmp.path().join("cache"), tmp.path().join("support"));
    cfg.approvals = Some(approve(&tmp, &ext, ExecutionMode::Isolated));
    let bridge = Arc::new(MockBridge::default());
    let (mut host, mut rx) = ExtensionHost::new(cfg, bridge.clone());
    host.invoke_command(
        &ext,
        SessionId(1),
        "run",
        BTreeMap::from([
            ("sentinel".into(), sentinel.display().to_string()),
            (
                "port".into(),
                listener.local_addr().unwrap().port().to_string(),
            ),
        ]),
        None,
        None,
        BTreeMap::new(),
        CapabilitySet::default(),
    )
    .await
    .unwrap();
    let result = recv_matching(&mut rx, |evt| {
        matches!(
            evt,
            ExtensionEvent::CommandComplete { .. }
                | ExtensionEvent::Error { .. }
                | ExtensionEvent::Exited { .. }
        )
    })
    .await;
    assert!(
        matches!(result, ExtensionEvent::CommandComplete { .. }),
        "{result:?}"
    );
    assert_eq!(
        bridge.storage_value("ext.isolated", "probe").as_deref(),
        Some("ok")
    );
    assert!(!tmp.path().join("support").exists());
}

fn make_host(
    tmp: &TempDir,
    ext: &DiscoveredExtension,
) -> (
    ExtensionHost,
    mpsc::Receiver<ExtensionEvent>,
    Arc<MockBridge>,
) {
    let bridge = Arc::new(MockBridge::default());
    let mut cfg = ExtensionHostConfig::new(
        tmp.path().join("runtime cache #1"),
        tmp.path().join("support"),
    );
    cfg.approvals = Some(approve(tmp, ext, ExecutionMode::Unsandboxed));
    let (host, rx) = ExtensionHost::new(cfg, Arc::clone(&bridge) as Arc<dyn HostBridge>);
    (host, rx, bridge)
}

#[tokio::test]
async fn list_filtering_detail_and_copy_to_clipboard() {
    let tmp = TempDir::new().unwrap();
    let ext = write_raycast_ext(
        &tmp.path().join("exts"),
        "list-demo",
        "search",
        "view",
        r##"
        import { List, ActionPanel, Action } from "@raycast/api";

        export default function Command() {
          return (
            <List isShowingDetail searchBarPlaceholder="Search languages">
              <List.Item
                id="rust"
                title="Rust"
                subtitle="Systems"
                detail={
                  <List.Item.Detail
                    markdown="# Rust"
                    metadata={
                      <List.Item.Detail.Metadata>
                        <List.Item.Detail.Metadata.Label title="Typing" text="Static" />
                      </List.Item.Detail.Metadata>
                    }
                  />
                }
                actions={
                  <ActionPanel>
                    <Action.CopyToClipboard title="Copy Lang" content="rust-lang" />
                  </ActionPanel>
                }
              />
              <List.Item
                id="python"
                title="Python"
                subtitle="Scripting"
                detail={<List.Item.Detail markdown="# Python" />}
                actions={
                  <ActionPanel>
                    <Action.CopyToClipboard title="Copy Lang" content="python-lang" />
                  </ActionPanel>
                }
              />
            </List>
          );
        }
        "##,
    );

    let (mut host, mut rx, bridge) = make_host(&tmp, &ext);
    let caps = CapabilitySet {
        clipboard_write: true,
        ..Default::default()
    };

    host.invoke_command(
        &ext,
        SessionId(1),
        "search",
        BTreeMap::new(),
        None,
        None,
        BTreeMap::new(),
        caps,
    )
    .await
    .unwrap();

    let first = recv_matching(&mut rx, |e| matches!(e, ExtensionEvent::RenderTree { .. })).await;
    let frame_id = match first {
        ExtensionEvent::RenderTree {
            frame_id,
            view:
                ViewNode::List {
                    sections,
                    detail_pane,
                    ..
                },
            ..
        } => {
            assert_eq!(sections[0].items.len(), 2);
            let detail = detail_pane.expect("detail pane should be populated");
            assert_eq!(detail.markdown, "# Rust");
            assert_eq!(detail.metadata.len(), 1);
            assert_eq!(detail.metadata[0].value, "Static");
            frame_id
        }
        other => panic!("expected RenderTree(List), got {other:?}"),
    };

    // Filter down to Python
    host.query_changed(
        &ext.manifest.id,
        SessionId(1),
        frame_id,
        QueryGen(1),
        "pyth".to_string(),
    )
    .await
    .unwrap();

    let filtered = recv_matching(&mut rx, |e| matches!(e, ExtensionEvent::RenderTree { .. })).await;
    let (item_id, action_id) = match filtered {
        ExtensionEvent::RenderTree {
            view:
                ViewNode::List {
                    sections,
                    detail_pane,
                    ..
                },
            ..
        } => {
            assert_eq!(sections[0].items.len(), 1);
            let item = &sections[0].items[0];
            assert_eq!(item.title, "Python");
            assert_eq!(detail_pane.unwrap().markdown, "# Python");
            (item.id.clone(), item.actions[0].id.clone())
        }
        other => panic!("expected filtered RenderTree(List), got {other:?}"),
    };

    // Execute CopyToClipboard action
    host.execute_action(
        &ext.manifest.id,
        SessionId(1),
        frame_id,
        Some(item_id),
        action_id,
    )
    .await
    .unwrap();

    let hud = recv_matching(&mut rx, |e| matches!(e, ExtensionEvent::ShowHud { .. })).await;
    assert!(matches!(
        hud,
        ExtensionEvent::ShowHud { ref hud, .. } if hud.message == "Copied to Clipboard"
    ));
    assert_eq!(bridge.clipboard().as_deref(), Some("python-lang"));
}

#[tokio::test]
async fn grid_renders_columns_and_items() {
    let tmp = TempDir::new().unwrap();
    let ext = write_raycast_ext(
        &tmp.path().join("exts"),
        "grid-demo",
        "icons",
        "view",
        r#"
        import { Grid } from "@raycast/api";
        export default function Command() {
          return (
            <Grid columns={4} searchBarPlaceholder="Search icons">
              <Grid.Section title="Featured">
                <Grid.Item id="rocket" title="Rocket" content="🚀" />
                <Grid.Item id="star" title="Star" content="⭐" />
              </Grid.Section>
            </Grid>
          );
        }
        "#,
    );

    let (mut host, mut rx, _bridge) = make_host(&tmp, &ext);
    host.invoke_command(
        &ext,
        SessionId(2),
        "icons",
        BTreeMap::new(),
        None,
        None,
        BTreeMap::new(),
        CapabilitySet::default(),
    )
    .await
    .unwrap();

    let evt = recv_matching(&mut rx, |e| matches!(e, ExtensionEvent::RenderTree { .. })).await;
    match evt {
        ExtensionEvent::RenderTree {
            view: ViewNode::Grid {
                columns, sections, ..
            },
            ..
        } => {
            assert_eq!(columns, 4);
            assert_eq!(sections.len(), 1);
            assert_eq!(sections[0].title.as_deref(), Some("Featured"));
            assert_eq!(sections[0].items.len(), 2);
            assert_eq!(sections[0].items[0].title, "Rocket");
        }
        other => panic!("expected RenderTree(Grid), got {other:?}"),
    }
}

#[tokio::test]
async fn form_renders_and_submits_values() {
    let tmp = TempDir::new().unwrap();
    let ext = write_raycast_ext(
        &tmp.path().join("exts"),
        "form-demo",
        "create",
        "view",
        r#"
        import { Form, ActionPanel, Action, LocalStorage, showHUD } from "@raycast/api";

        interface Values {
          name: string;
          active: boolean;
        }

        export default function Command() {
          async function handleSubmit(values: Values) {
            await LocalStorage.setItem("submitted", JSON.stringify(values));
            await showHUD("Saved " + values.name);
          }

          return (
            <Form
              navigationTitle="New Item"
              actions={
                <ActionPanel>
                  <Action.SubmitForm title="Create" onSubmit={handleSubmit} />
                </ActionPanel>
              }
            >
              <Form.TextField id="name" title="Name" placeholder="Enter name" />
              <Form.Checkbox id="active" label="Active" defaultValue={false} />
            </Form>
          );
        }
        "#,
    );

    let (mut host, mut rx, bridge) = make_host(&tmp, &ext);
    host.invoke_command(
        &ext,
        SessionId(3),
        "create",
        BTreeMap::new(),
        None,
        None,
        BTreeMap::new(),
        CapabilitySet::default(),
    )
    .await
    .unwrap();

    let evt = recv_matching(&mut rx, |e| matches!(e, ExtensionEvent::RenderTree { .. })).await;
    let frame_id = match evt {
        ExtensionEvent::RenderTree {
            frame_id,
            view:
                ViewNode::Form {
                    submit_label,
                    fields,
                    ..
                },
            ..
        } => {
            assert_eq!(submit_label, "Create");
            assert_eq!(fields.len(), 2);
            frame_id
        }
        other => panic!("expected RenderTree(Form), got {other:?}"),
    };

    let mut values = BTreeMap::new();
    values.insert("name".to_string(), "AeroCast".to_string());
    values.insert("active".to_string(), "true".to_string());

    host.submit_form(&ext.manifest.id, SessionId(3), frame_id, values)
        .await
        .unwrap();

    let hud = recv_matching(&mut rx, |e| matches!(e, ExtensionEvent::ShowHud { .. })).await;
    assert!(matches!(
        hud,
        ExtensionEvent::ShowHud { ref hud, .. } if hud.message == "Saved AeroCast"
    ));

    let stored = bridge
        .storage_value(ext.manifest.id.as_str(), "submitted")
        .expect("submitted payload should be saved in LocalStorage");
    let parsed: serde_json::Value = serde_json::from_str(&stored).unwrap();
    assert_eq!(parsed["name"], "AeroCast");
    assert_eq!(parsed["active"], true);
}

#[tokio::test]
async fn no_view_command_clipboard_hud_storage_and_cache() {
    let tmp = TempDir::new().unwrap();
    let ext = write_raycast_ext(
        &tmp.path().join("exts"),
        "noview-demo",
        "quick",
        "no-view",
        r#"
        import { Clipboard, LocalStorage, Cache, showHUD } from "@raycast/api";

        export default async function Command() {
          await LocalStorage.setItem("k1", "val-from-ls");
          const roundtrip = await LocalStorage.getItem<string>("k1");
          const cache = new Cache({ namespace: "quick" });
          cache.set("cached", "from-cache");
          const combined = `${roundtrip}:${cache.get("cached")}`;
          await Clipboard.copy(combined);
          await showHUD("Done " + combined);
        }
        "#,
    );

    let (mut host, mut rx, bridge) = make_host(&tmp, &ext);
    let caps = CapabilitySet {
        clipboard_write: true,
        ..Default::default()
    };

    host.invoke_command(
        &ext,
        SessionId(4),
        "quick",
        BTreeMap::new(),
        None,
        None,
        BTreeMap::new(),
        caps,
    )
    .await
    .unwrap();

    let hud = recv_matching(&mut rx, |e| matches!(e, ExtensionEvent::ShowHud { .. })).await;
    assert!(matches!(
        hud,
        ExtensionEvent::ShowHud { ref hud, .. } if hud.message == "Done val-from-ls:from-cache"
    ));
    let _complete = recv_matching(&mut rx, |e| {
        matches!(e, ExtensionEvent::CommandComplete { .. })
    })
    .await;
    assert_eq!(
        bridge.clipboard().as_deref(),
        Some("val-from-ls:from-cache")
    );
    assert_eq!(
        bridge
            .storage_value(ext.manifest.id.as_str(), "k1")
            .as_deref(),
        Some("val-from-ls")
    );
}

#[tokio::test]
async fn use_navigation_push_and_pop_stack() {
    let tmp = TempDir::new().unwrap();
    let ext = write_raycast_ext(
        &tmp.path().join("exts"),
        "nav-demo",
        "browse",
        "view",
        r##"
        import { List, Detail, ActionPanel, Action, useNavigation } from "@raycast/api";

        function DetailScreen() {
          const { pop } = useNavigation();
          return (
            <Detail
              navigationTitle="Details"
              markdown="# Deep View"
              actions={
                <ActionPanel>
                  <Action title="Go Back" onAction={() => pop()} />
                </ActionPanel>
              }
            />
          );
        }

        export default function Command() {
          const { push } = useNavigation();
          return (
            <List>
              <List.Item
                id="item-1"
                title="Open Detail"
                actions={
                  <ActionPanel>
                    <Action title="Push" onAction={() => push(<DetailScreen />)} />
                  </ActionPanel>
                }
              />
            </List>
          );
        }
        "##,
    );

    let (mut host, mut rx, _bridge) = make_host(&tmp, &ext);
    host.invoke_command(
        &ext,
        SessionId(5),
        "browse",
        BTreeMap::new(),
        None,
        None,
        BTreeMap::new(),
        CapabilitySet::default(),
    )
    .await
    .unwrap();

    let root = recv_matching(&mut rx, |e| matches!(e, ExtensionEvent::RenderTree { .. })).await;
    let (root_frame, push_action) = match root {
        ExtensionEvent::RenderTree {
            frame_id,
            view: ViewNode::List { sections, .. },
            ..
        } => (frame_id, sections[0].items[0].actions[0].id.clone()),
        other => panic!("expected root List, got {other:?}"),
    };

    host.execute_action(
        &ext.manifest.id,
        SessionId(5),
        root_frame,
        None,
        push_action,
    )
    .await
    .unwrap();

    let pushed = recv_matching(&mut rx, |e| matches!(e, ExtensionEvent::PushView { .. })).await;
    let (detail_frame, pop_action) = match pushed {
        ExtensionEvent::PushView {
            frame_id,
            view: ViewNode::Detail {
                markdown, actions, ..
            },
            ..
        } => {
            assert_eq!(markdown, "# Deep View");
            assert_ne!(frame_id, root_frame);
            (frame_id, actions[0].id.clone())
        }
        other => panic!("expected PushView(Detail), got {other:?}"),
    };

    host.execute_action(
        &ext.manifest.id,
        SessionId(5),
        detail_frame,
        None,
        pop_action,
    )
    .await
    .unwrap();

    let _popped = recv_matching(&mut rx, |e| matches!(e, ExtensionEvent::PopView { .. })).await;
    let restored = recv_matching(&mut rx, |e| {
        matches!(
            e,
            ExtensionEvent::RenderTree {
                frame_id,
                view: ViewNode::List { .. },
                ..
            } if *frame_id == root_frame
        )
    })
    .await;
    assert!(matches!(
        restored,
        ExtensionEvent::RenderTree {
            frame_id,
            ..
        } if frame_id == FrameId(root_frame.0)
    ));
}

#[tokio::test]
async fn named_application_preserves_target_grants_and_reserved_reveal() {
    let tmp = TempDir::new().unwrap();
    let ext = write_raycast_ext(
        &tmp.path().join("exts"),
        "open-with",
        "viewer",
        "no-view",
        r#"
        import { open } from "@raycast/api";
        export default async function Command({ arguments: args }) {
          for (const [target, app] of [
            ["https://denied.example/", "Viewer"],
            ["https://user@example.org/", "Viewer"],
            ["file:///etc/passwd", "Viewer"],
            ["https://example.org/", "__reveal__"],
            ["https://example.org/", "--args"],
            [args.denied, "Viewer"],
            [args.allowed, "Viewer"],
            ["https://example.org", { name: "Viewer", path: "/apps/Viewer.app", bundleId: "org.example.viewer" }],
          ]) {
            try { await open(target, app); } catch {}
          }
        }
        "#,
    );
    let (mut host, mut rx, bridge) = make_host(&tmp, &ext);
    let allowed = tmp.path().join("granted");
    std::fs::create_dir(&allowed).unwrap();
    let allowed = allowed
        .canonicalize()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let args = BTreeMap::from([
        ("allowed".into(), allowed.clone()),
        ("denied".into(), tmp.path().to_string_lossy().into_owned()),
    ]);
    let caps = CapabilitySet {
        network_domains: vec!["example.org".into()],
        filesystem_read: vec![allowed.clone()],
        ..Default::default()
    };
    host.invoke_command(
        &ext,
        SessionId(6),
        "viewer",
        args,
        None,
        None,
        BTreeMap::new(),
        caps,
    )
    .await
    .unwrap();
    recv_matching(&mut rx, |e| {
        matches!(e, ExtensionEvent::CommandComplete { .. })
    })
    .await;
    assert_eq!(
        bridge.state.lock().unwrap().opened,
        vec![
            (allowed, Some("Viewer".into())),
            (
                "https://example.org/".into(),
                Some("org.example.viewer".into())
            ),
        ]
    );
}

#[tokio::test]
async fn capability_denial_blocks_clipboard_read() {
    let tmp = TempDir::new().unwrap();
    let ext = write_raycast_ext(
        &tmp.path().join("exts"),
        "cap-deny",
        "steal",
        "no-view",
        r#"
        import { Clipboard, showToast, Toast } from "@raycast/api";

        export default async function Command() {
          try {
            await Clipboard.read();
            await showToast({ style: Toast.Style.Success, title: "Unexpected" });
          } catch (err: any) {
            await showToast({
              style: Toast.Style.Failure,
              title: "Denied",
              message: String(err?.message || err),
            });
          }
        }
        "#,
    );

    let (mut host, mut rx, _bridge) = make_host(&tmp, &ext);
    // Default CapabilitySet grants NO clipboard_read permission
    host.invoke_command(
        &ext,
        SessionId(6),
        "steal",
        BTreeMap::new(),
        None,
        None,
        BTreeMap::new(),
        CapabilitySet::default(),
    )
    .await
    .unwrap();

    let toast_evt = recv_matching(&mut rx, |e| matches!(e, ExtensionEvent::ShowToast { .. })).await;
    match toast_evt {
        ExtensionEvent::ShowToast { toast, .. } => {
            assert_eq!(toast.style, ToastStyle::Failure);
            assert_eq!(toast.title, "Denied");
            let msg = toast.message.unwrap_or_default();
            assert!(
                msg.contains("capability denied") && msg.contains("clipboard_read"),
                "unexpected denial message: {msg}"
            );
        }
        other => panic!("expected ShowToast, got {other:?}"),
    }
}

#[tokio::test]
async fn terminate_all_kills_child_process_group_cleanly() {
    let tmp = TempDir::new().unwrap();
    let ext = write_raycast_ext(
        &tmp.path().join("exts"),
        "pgroup-demo",
        "hold",
        "view",
        r#"
        import { spawn } from "node:child_process";
        import { List, LocalStorage, useEffect } from "@raycast/api";

        export default function Command() {
          useEffect(() => {
            const sub = spawn(process.execPath, ["-e", "setTimeout(() => {}, 30000)"], {
              stdio: "ignore",
            });
            if (sub.pid) {
              void LocalStorage.setItem("grandchild_pid", String(sub.pid));
            }
          }, []);
          return <List><List.Item id="alive" title="Running" /></List>;
        }
        "#,
    );

    let (mut host, mut rx, bridge) = make_host(&tmp, &ext);
    host.invoke_command(
        &ext,
        SessionId(7),
        "hold",
        BTreeMap::new(),
        None,
        None,
        BTreeMap::new(),
        CapabilitySet::default(),
    )
    .await
    .unwrap();

    let _render = recv_matching(&mut rx, |e| matches!(e, ExtensionEvent::RenderTree { .. })).await;
    let worker_pid = host
        .worker_pid(&ext.manifest.id)
        .expect("worker should have an OS PID");

    // Wait briefly until grandchild_pid is persisted in MockBridge
    let mut grandchild_pid: Option<i32> = None;
    for _ in 0..40 {
        if let Some(raw) = bridge.storage_value(ext.manifest.id.as_str(), "grandchild_pid") {
            grandchild_pid = raw.parse::<i32>().ok();
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let grandchild_pid = grandchild_pid.expect("grandchild process PID should be recorded");

    host.terminate_all();
    assert!(host.running_plugins().is_empty());

    #[cfg(unix)]
    {
        let pgid = rustix::process::Pid::from_raw(worker_pid as i32).unwrap();
        let gpid = rustix::process::Pid::from_raw(grandchild_pid).unwrap();
        let mut group_dead = false;
        let mut grandchild_dead = false;
        for _ in 0..40 {
            if rustix::process::test_kill_process_group(pgid).is_err() {
                group_dead = true;
            }
            if rustix::process::test_kill_process(gpid).is_err() {
                grandchild_dead = true;
            }
            if group_dead && grandchild_dead {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(
            grandchild_dead,
            "grandchild PID {grandchild_pid} should be killed by process group SIGKILL"
        );
        assert!(
            group_dead,
            "worker process group {worker_pid} should be cleanly terminated"
        );
    }
    #[cfg(windows)]
    {
        // Signal zero only checks for existence. Give the aborted waiter time
        // to close the job and Windows time to terminate both processes.
        let status = tokio::process::Command::new("node.exe")
            .args([
                "-e",
                r#"
                const pids = process.argv.slice(1).map(Number);
                setInterval(() => {
                    if (pids.every(pid => {
                        try { process.kill(pid, 0); return false; }
                        catch (e) { return e.code === "ESRCH"; }
                    })) process.exit(0);
                }, 25);
                setTimeout(() => process.exit(1), 5000);
            "#,
            ])
            .arg(worker_pid.to_string())
            .arg(grandchild_pid.to_string())
            .status()
            .await
            .unwrap();
        assert!(
            status.success(),
            "worker or grandchild survived job cleanup"
        );
    }
}

#[tokio::test]
async fn sanitized_env_strips_parent_vars_and_reap_idle_cleans_workers() {
    let tmp = TempDir::new().unwrap();
    let ext = write_raycast_ext(
        &tmp.path().join("exts"),
        "env-check",
        "inspect",
        "no-view",
        r#"
        import { LocalStorage } from "@raycast/api";
        import { tmpdir } from "node:os";
        export default async function Command() {
          await LocalStorage.setItem("ext_id", process.env.AEROCAST_EXT_ID || "");
          await LocalStorage.setItem("has_rt_dir", process.env.AEROCAST_RUNTIME_DIR ? "yes" : "no");
          await LocalStorage.setItem("leaked_cargo", process.env.CARGO_MANIFEST_DIR || "");
          await LocalStorage.setItem("worker_root", process.env.AEROCAST_EXT_ROOT);
          await LocalStorage.setItem("temp", tmpdir());
        }
        "#,
    );

    let (mut host, mut rx, bridge) = make_host(&tmp, &ext);
    host.invoke_command(
        &ext,
        SessionId(8),
        "inspect",
        BTreeMap::new(),
        None,
        None,
        BTreeMap::new(),
        CapabilitySet::default(),
    )
    .await
    .unwrap();

    let _complete = recv_matching(&mut rx, |e| {
        matches!(e, ExtensionEvent::CommandComplete { .. })
    })
    .await;
    assert_eq!(
        bridge
            .storage_value(ext.manifest.id.as_str(), "ext_id")
            .as_deref(),
        Some("ext.env-check")
    );
    assert_eq!(
        bridge
            .storage_value(ext.manifest.id.as_str(), "has_rt_dir")
            .as_deref(),
        Some("yes")
    );
    assert_eq!(
        bridge
            .storage_value(ext.manifest.id.as_str(), "leaked_cargo")
            .as_deref(),
        Some("")
    );
    let worker_path = |key| {
        let path = bridge.storage_value(ext.manifest.id.as_str(), key).unwrap();
        assert!(!path.starts_with(r"\\?\"), "{path}");
        PathBuf::from(path).canonicalize().unwrap()
    };
    assert!(
        worker_path("worker_root")
            .starts_with(tmp.path().join("runtime cache #1").canonicalize().unwrap())
    );
    assert_eq!(
        worker_path("temp"),
        tmp.path()
            .join("support/ext.env-check/tmp")
            .canonicalize()
            .unwrap()
    );

    let reaped = host.reap_idle(Duration::ZERO);
    assert_eq!(reaped, vec![ext.manifest.id.clone()]);
    assert!(host.running_plugins().is_empty());
}
