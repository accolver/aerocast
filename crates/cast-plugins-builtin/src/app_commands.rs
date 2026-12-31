//! Native application actions. See `../APP_INTEGRATIONS.md` for the connector contract.

use cast_platform::{AppCommand, InstalledApp, PlatformBackend};
use cast_plugin_api::{CatalogEntry, PluginActionOutcome};
use cast_protocol::{ActionId, ActionNode, StableCommandKey};
use std::collections::{BTreeMap, HashSet};

#[cfg(test)]
mod tests;

struct Command {
    id: &'static str,
    alternate: bool,
    title: &'static str,
    keywords: &'static [&'static str],
    operation: AppCommand,
}

const COMMANDS: &[Command] = &[
    Command {
        id: "create_note",
        alternate: true,
        title: "Create Note",
        keywords: &["new note", "blank note"],
        operation: AppCommand::NewNote,
    },
    Command {
        id: "compose_email",
        alternate: true,
        title: "Compose Email",
        keywords: &["new message", "new email", "write mail"],
        operation: AppCommand::ComposeEmail,
    },
    Command {
        id: "open_downloads",
        alternate: true,
        title: "Open Downloads",
        keywords: &["downloads folder"],
        operation: AppCommand::OpenDownloads,
    },
    Command {
        id: "open_home",
        alternate: false,
        title: "Open Home Folder",
        keywords: &["home directory", "user folder"],
        operation: AppCommand::OpenHome,
    },
];

pub(super) fn key(parent: &StableCommandKey, action: &str) -> StableCommandKey {
    StableCommandKey(format!("{}#{action}", parent.as_str()))
}

pub(super) fn attach(
    backend: &dyn PlatformBackend,
    app: &InstalledApp,
    parent: &mut CatalogEntry,
    reserved: &mut HashSet<StableCommandKey>,
) -> Vec<CatalogEntry> {
    let mut mirrors = Vec::new();
    for command in COMMANDS {
        if !backend.supports_app_command(app, command.operation) {
            continue;
        }
        let stable_key = key(&parent.stable_key, command.id);
        if !reserved.insert(stable_key.clone()) {
            continue;
        }
        let action = ActionNode {
            id: ActionId(command.id.into()),
            title: command.title.into(),
            shortcut: command.alternate.then(|| "Mod+Enter".into()),
            destructive: false,
            section: Some("App Commands".into()),
        };
        let details = parent.actions.iter().position(|a| a.id.0 == "copy_path");
        if let Some(index) = details {
            parent.actions[index].section = Some("Details".into());
            if command.alternate {
                parent.actions[index].shortcut = Some("Mod+Shift+Enter".into());
            }
        }
        parent
            .actions
            .insert(details.unwrap_or(parent.actions.len()), action.clone());
        mirrors.push(CatalogEntry {
            stable_key,
            plugin_id: parent.plugin_id.clone(),
            title: command.title.into(),
            subtitle: Some(app.name.clone()),
            keywords: command.keywords.iter().map(|s| (*s).into()).collect(),
            icon: parent.icon.clone(),
            category: "App Command".into(),
            priority: parent.priority - 1,
            actions: vec![ActionNode {
                shortcut: Some("Enter".into()),
                section: None,
                ..action
            }],
            payload: BTreeMap::from([
                ("app_id".into(), app.app_id.clone()),
                ("app_command".into(), command.id.into()),
                ("app_name".into(), app.name.clone()),
            ]),
        });
    }
    mirrors
}

pub(super) fn execute(
    backend: &dyn PlatformBackend,
    app_id: &str,
    action_id: &str,
) -> PluginActionOutcome {
    let Some(command) = COMMANDS.iter().find(|c| c.id == action_id) else {
        return PluginActionOutcome::Error("Unknown application command".into());
    };
    // Catalog payloads can outlive an installation. Never use a payload path or a
    // display name to select the handler, even on the parent app's action panel.
    let apps = match backend.discover_apps() {
        Ok(apps) => apps,
        Err(error) => return PluginActionOutcome::Error(error.to_string()),
    };
    let Some(app) = apps.iter().find(|app| app.app_id == app_id) else {
        return PluginActionOutcome::Error("Application is no longer installed".into());
    };
    let mirror_id = format!("{app_id}#{action_id}");
    if apps.iter().any(|candidate| candidate.app_id == mirror_id)
        || !backend.supports_app_command(app, command.operation)
    {
        return PluginActionOutcome::Error("Application command is unavailable".into());
    }
    match backend.run_app_command(app, command.operation) {
        Ok(()) => PluginActionOutcome::Done {
            hide_overlay: true,
            hud: None,
            toast: None,
        },
        Err(error) => PluginActionOutcome::Error(error.to_string()),
    }
}
