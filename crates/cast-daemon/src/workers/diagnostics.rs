//! Settings receives only local status, never clipboard items or account data.
use super::*;
use cast_plugin_api::{PluginRuntimeHost, PluginRuntimeKind};
use std::collections::BTreeMap;

type Payload = BTreeMap<String, String>;

fn native_shortcuts(status: &serde_json::Value, payload: &mut Payload) {
    use cast_platform::hotkey::canonical;
    if let Some(summary) = status["hotkeys"].as_str()
        && !status["hotkey_errors"].is_array()
    {
        payload.insert("hotkeys".into(), summary.into());
        if let Some((_, failed)) = summary
            .split_once("; unavailable: ")
            .or_else(|| summary.split_once("no available X11 shortcuts: "))
        {
            let chords = failed
                .split('.')
                .next()
                .unwrap_or_default()
                .split(',')
                .filter_map(|s| canonical(s).ok())
                .take(5)
                .collect::<Vec<_>>();
            if !chords.is_empty() {
                payload.insert("failed-hotkeys".into(), chords.join(", "));
            }
        }
    }
    if let Some(chord) = status["launcher_hotkey"]
        .as_str()
        .and_then(|s| canonical(s).ok())
    {
        payload.insert("active-launcher".into(), chord);
    } else if status["launcher_hotkey_error"].is_string() || status["hotkey_errors"].is_array() {
        payload.insert("launcher-failed".into(), "true".into());
    }
    if let Some(errors) = status["hotkey_errors"].as_array() {
        let failed = errors
            .iter()
            // Windows uses "chord: reason"; Carbon may append "(kept …) — reason".
            // Never include OS error strings or application names in the payload.
            .filter_map(|value| canonical(value.as_str()?.split([':', ' ']).next()?).ok())
            .take(5)
            .collect::<Vec<_>>();
        if !failed.is_empty() {
            payload.insert("failed-hotkeys".into(), failed.join(", "));
        }
    }
}

// Snapshot live state on the brain, but defer all filesystem probes to the
// action worker. Opening Settings or filtering its rows runs no probes.
pub(super) fn prepare(
    brain: &BrainHost,
    payload: &mut Payload,
) -> impl FnOnce(&mut Payload) + use<> {
    let config = brain.state.config();
    let history = brain.history_status();
    if history["sleep_monitor_ready"] == false {
        payload.insert("monitor-unavailable".into(), "true".into());
    }
    for key in ["capture", "storage"] {
        if let Some(value) = history[key].as_str() {
            payload.insert(key.into(), value.into());
        }
    }
    let inactive = config
        .hotkeys
        .iter()
        .filter(|(key, _)| config.clipboard.enabled || !key.starts_with("builtin.clipboard:"))
        .filter(|(key, _)| !brain.state.hotkey_available(key))
        .filter_map(|(_, chord)| cast_platform::hotkey::canonical(chord).ok())
        .take(5)
        .collect::<Vec<_>>();
    if !inactive.is_empty() {
        payload.insert("inactive-hotkeys".into(), inactive.join(", "));
    }
    let js = brain
        .state
        .plugins()
        .iter()
        .any(|p| p.enabled && p.manifest.runtime == PluginRuntimeKind::NodeCompat);
    let node = config.extensions.node_path.clone();
    #[cfg(target_os = "linux")]
    let profile = brain.backend.profile();
    move |payload| {
        let desktop = desktop_status();
        native_shortcuts(&desktop, payload);
        if desktop["tray"]
            .as_str()
            .is_some_and(|s| s.contains("unavailable"))
        {
            payload.insert("tray-unavailable".into(), "true".into());
        }
        if desktop["start_at_login"]
            .as_str()
            .is_some_and(|s| s.starts_with("config invalid or changed"))
        {
            payload.insert("config-changed".into(), "true".into());
        }
        if js {
            let runtime = cast_ext_host::NodeCompatRuntimeHost {
                node_path: node.as_deref().map(extensions::expand_tilde),
                bun_path: None,
            };
            if !runtime.is_available() || runtime.node_path.is_some_and(|path| !path.is_file()) {
                payload.insert("missing-js".into(), "true".into());
            }
        }
        #[cfg(target_os = "linux")]
        {
            use cast_backend_linux::capabilities::find_fixed_tool;
            let helper = match profile {
                OsProfile::LinuxX11 => "xclip",
                _ => "wl-copy",
            };
            if find_fixed_tool(helper).is_none() {
                payload.insert("missing-copy".into(), helper.into());
            }
        }
    }
}

#[test]
fn diagnostics_keeps_fallback_launcher_but_not_private_errors() {
    let mut payload = Payload::new();
    let status = serde_json::json!({
        "launcher_hotkey": "alt-space",
        "hotkey_errors": ["ctrl-shift-x: private OS message", "other private error"],
    });
    native_shortcuts(&status, &mut payload);
    assert_eq!(payload["active-launcher"], "alt-space");
    assert_eq!(payload["failed-hotkeys"], "ctrl-shift-x");
    assert!(!payload.contains_key("launcher-failed"));
}

#[test]
fn diagnostics_extracts_only_valid_chords_from_x11_failures() {
    let mut payload = Payload::new();
    native_shortcuts(
        &serde_json::json!({
            "hotkeys": "X11: 1/3 registered; unavailable: ctrl-enter, alt-space. Bind a desktop shortcut",
        }),
        &mut payload,
    );
    assert_eq!(payload["failed-hotkeys"], "ctrl-enter, alt-space");
}

#[test]
fn first_run_hint_survives_hidden_startup_and_never_replaces_a_query_or_result() {
    use cast_protocol::ViewNode;
    let config = AeroCastConfig::default_for_profile(OsProfile::LinuxX11);
    let mut state = LauncherState::new(config, cast_platform::BackendCapabilities::empty());
    let mailbox = UiMailbox::new(state.snapshot(), |_| {});
    mailbox.show_first_run_hint("ctrl-alt-z");
    mailbox.publish(BrainToUi::Snapshot(state.snapshot()));
    state.show(None, SimInstant(0), SimWallTime(0));
    let root = state.snapshot();
    mailbox.publish(BrainToUi::Snapshot(root.clone()));
    let mut painted = mailbox.read_latest().1;
    let Some(ViewNode::List {
        search_placeholder, ..
    }) = &mut painted.active_view
    else {
        panic!("expected launcher search");
    };
    assert!(search_placeholder.contains("setup"));
    assert!(search_placeholder.contains('Z'));
    let Some(ViewNode::List {
        search_placeholder: original,
        ..
    }) = &root.active_view
    else {
        unreachable!()
    };
    search_placeholder.clone_from(original);
    assert_eq!(painted, root);
    let Some(ViewNode::List { query, .. }) = &mut painted.active_view else {
        unreachable!()
    };
    *query = "editor".into();
    mailbox.publish(BrainToUi::Snapshot(painted.clone()));
    assert_eq!(mailbox.read_latest().1, painted);
    mailbox.publish(BrainToUi::Snapshot(root.clone()));
    assert_eq!(mailbox.read_latest().1, root);
}
