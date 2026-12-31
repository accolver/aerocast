//! Settings receives only local status, never clipboard items or account data.
use super::*;
use cast_plugin_api::{PluginRuntimeHost, PluginRuntimeKind};
use std::collections::BTreeMap;

type Payload = BTreeMap<String, String>;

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
        let desktop = crate::desktop::status();
        crate::hotkeys::status::setup(payload);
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
fn first_run_hint_survives_hidden_startup_and_never_replaces_a_query_or_result() {
    use cast_protocol::ViewNode;
    let mut config = AeroCastConfig::default_for_profile(OsProfile::LinuxX11);
    config.general.hotkey = "ctrl-alt-z".into();
    let mut state = LauncherState::new(config, cast_platform::BackendCapabilities::empty());
    state.enable_first_run_hint(OsProfile::LinuxX11);
    let mailbox = UiMailbox::new(state.display_snapshot(), |_| {});
    state.show(None, SimInstant(0), SimWallTime(0));
    let root = state.snapshot();
    mailbox.publish(BrainToUi::Snapshot(state.display_snapshot()));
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
    let Some(ViewNode::List { frame_id, .. }) = painted.active_view else {
        unreachable!()
    };
    for text in ["editor", ""] {
        state.handle_intent(
            UiIntent::QueryChanged {
                session_id: root.session_id.unwrap(),
                frame_id,
                query: text.into(),
            },
            SimInstant(1),
            SimWallTime(1),
        );
        mailbox.publish(BrainToUi::Snapshot(state.display_snapshot()));
        assert_eq!(mailbox.read_latest().1, state.snapshot());
    }
}
