use super::*;
use crate::AppsPlugin;
use cast_platform::{BackendCapabilities, FrontmostApp, OsProfile, PasteOutcome, PlatformError};
use cast_plugin_api::BuiltinPlugin;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Backend {
    apps: Mutex<Vec<InstalledApp>>,
    runs: Mutex<Vec<(InstalledApp, AppCommand)>>,
}

impl PlatformBackend for Backend {
    fn discover_apps(&self) -> Result<Vec<InstalledApp>, PlatformError> {
        Ok(self.apps.lock().unwrap().clone())
    }

    fn supports_app_command(&self, app: &InstalledApp, command: AppCommand) -> bool {
        use AppCommand::*;
        matches!(
            (app.app_id.as_str(), command),
            ("md.obsidian", NewNote)
                | ("com.apple.mail", ComposeEmail)
                | ("com.apple.finder", OpenHome | OpenDownloads)
        )
    }

    fn run_app_command(
        &self,
        app: &InstalledApp,
        command: AppCommand,
    ) -> Result<(), PlatformError> {
        self.runs.lock().unwrap().push((app.clone(), command));
        Ok(())
    }

    fn launch_app(&self, _: &InstalledApp) -> Result<(), PlatformError> {
        panic!("command must not fall back to launch")
    }

    fn open_url_or_path(&self, _: &str) -> Result<(), PlatformError> {
        panic!("command must not use the default handler")
    }

    fn profile(&self) -> OsProfile {
        OsProfile::Macos
    }

    fn capabilities(&self) -> BackendCapabilities {
        BackendCapabilities::empty()
    }

    fn frontmost_app(&self) -> Option<FrontmostApp> {
        None
    }

    fn write_clipboard(&self, _: &str, _: bool, _: [u8; 16]) -> Result<(), PlatformError> {
        unreachable!()
    }

    fn paste_to_origin_app(
        &self,
        _: &FrontmostApp,
        _: &str,
        _: [u8; 16],
    ) -> Result<PasteOutcome, PlatformError> {
        unreachable!()
    }

    fn is_session_locked(&self) -> bool {
        false
    }
}

fn app(id: &str, name: &str) -> InstalledApp {
    InstalledApp {
        app_id: id.into(),
        name: name.into(),
        path: format!("/Applications/{name}.app").into(),
        keywords: vec![],
    }
}

fn setup(apps: Vec<InstalledApp>) -> (AppsPlugin, Arc<Backend>) {
    let backend = Arc::new(Backend {
        apps: Mutex::new(apps),
        ..Default::default()
    });
    let plugin = AppsPlugin {
        backend: backend.clone(),
    };
    (plugin, backend)
}

#[test]
fn panel_and_search_run_the_same_native_operations() {
    let (plugin, backend) = setup(vec![
        app("md.obsidian", "Obsidian"),
        app("com.apple.mail", "Mail"),
        app("com.apple.finder", "Finder"),
        app("unrelated", "Obsidian"),
    ]);
    let entries = plugin.root_items();
    assert_eq!(entries.len(), 8);
    for (id, action, operation) in [
        ("md.obsidian", "create_note", AppCommand::NewNote),
        ("com.apple.mail", "compose_email", AppCommand::ComposeEmail),
        (
            "com.apple.finder",
            "open_downloads",
            AppCommand::OpenDownloads,
        ),
        ("com.apple.finder", "open_home", AppCommand::OpenHome),
    ] {
        let parent = entries
            .iter()
            .find(|row| row.stable_key.command_id() == Some(id))
            .unwrap();
        assert_eq!(parent.actions[0].id.0, "open");
        let panel = parent.actions.iter().find(|a| a.id.0 == action).unwrap();
        let alternate = cast_protocol::LocalEnter::Mod
            .resolve(&parent.actions)
            .unwrap()
            .1;
        if operation != AppCommand::OpenHome {
            assert_eq!(alternate.id, panel.id);
        }
        assert_eq!(
            cast_protocol::LocalEnter::ModShift
                .resolve(&parent.actions)
                .unwrap()
                .1
                .id
                .0,
            "copy_path"
        );
        let key = format!("builtin.apps:{id}#{action}");
        let mirror = entries.iter().find(|e| e.stable_key.0 == key).unwrap();
        assert!(mirror.mirrors_app_action(parent, &panel.id));
        assert_eq!(mirror.actions.len(), 1);
        assert_eq!(mirror.actions[0].id, panel.id);
        assert_eq!(mirror.title, panel.title);
        assert_eq!(mirror.payload["app_id"], id);
        assert_eq!(mirror.payload["app_command"], action);
        assert_eq!(mirror.payload["app_name"], parent.title);
        assert_eq!(mirror.icon, parent.icon);
        for row in [parent, mirror] {
            assert!(matches!(
                plugin.execute(&row.stable_key, action, &row.payload, None),
                PluginActionOutcome::Done { .. }
            ));
            let runs = std::mem::take(&mut *backend.runs.lock().unwrap());
            assert_eq!(runs, vec![(app(id, &parent.title), operation)]);
        }
    }
}

#[test]
fn real_app_id_takes_precedence_over_both_command_surfaces() {
    let (plugin, _) = setup(vec![
        app("md.obsidian", "Obsidian"),
        app("md.obsidian#create_note", "Other"),
    ]);
    let rows = plugin.root_items();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].title, "Other");
    assert!(rows[0].actions.iter().all(|a| a.id.0 != "create_note"));
}

#[test]
fn stale_mismatched_and_unsupported_commands_fail_closed() {
    let (plugin, backend) = setup(vec![app("md.obsidian", "Obsidian")]);
    let rows = plugin.root_items();
    let parent = &rows[0];
    let mirror = &rows[1];
    for (row, action) in [
        (parent, "compose_email"),
        (parent, "unknown"),
        (mirror, "open"),
        (mirror, "copy_path"),
    ] {
        assert!(matches!(
            plugin.execute(&row.stable_key, action, &row.payload, None),
            PluginActionOutcome::Error(_)
        ));
    }
    assert!(matches!(
        plugin.execute(&parent.stable_key, "create_note", &mirror.payload, None),
        PluginActionOutcome::Error(_)
    ));
    backend.apps.lock().unwrap().clear();
    for row in &rows {
        assert!(matches!(
            plugin.execute(&row.stable_key, "create_note", &row.payload, None),
            PluginActionOutcome::Error(_)
        ));
    }
    assert!(backend.runs.lock().unwrap().is_empty());
}
