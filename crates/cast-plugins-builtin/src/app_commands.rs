//! Native application actions. See `../APP_INTEGRATIONS.md` for the connector contract.

use cast_platform::{AppCommand, InstalledApp, NamedNote, PlatformBackend};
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

mod catalog;
use catalog::COMMANDS;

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
    dispatch(backend, app_id, action_id, None, &|| false)
}

pub(super) fn submit(
    backend: &dyn PlatformBackend,
    stable_key: &StableCommandKey,
    action_id: &str,
    values: &BTreeMap<String, String>,
    cancelled: &dyn Fn() -> bool,
) -> PluginActionOutcome {
    let Some(app_id) = stable_key
        .as_str()
        .strip_prefix("builtin.apps:")
        .and_then(|id| id.strip_suffix("#create_named_note"))
        .filter(|id| !id.is_empty() && action_id == "create_named_note")
    else {
        return PluginActionOutcome::Error("Invalid note command".into());
    };
    let Some(note) = values
        .get("vault")
        .zip(values.get("title"))
        .filter(|_| values.len() == 2)
        .and_then(|(vault, title)| NamedNote::new(vault, title))
    else {
        return PluginActionOutcome::Error(
            "Enter a vault name and note title without paths or invalid filename characters."
                .into(),
        );
    };
    dispatch(backend, app_id, action_id, Some(&note), cancelled)
}

fn dispatch(
    backend: &dyn PlatformBackend,
    app_id: &str,
    action_id: &str,
    note: Option<&NamedNote>,
    cancelled: &dyn Fn() -> bool,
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
    if cancelled() {
        return PluginActionOutcome::Error("Cancelled".into());
    }
    let result = match (command.operation, note) {
        (AppCommand::CreateNamedNote, None) => {
            return PluginActionOutcome::PushForm {
                title: command.title.into(),
                submit_label: "Create Note".into(),
                fields: [
                    ("vault", "Vault", "Vault name"),
                    ("title", "Title", "Note title"),
                ]
                .into_iter()
                .map(|(id, label, placeholder)| cast_protocol::FormField {
                    id: id.into(),
                    label: label.into(),
                    placeholder: placeholder.into(),
                    kind: cast_protocol::FormFieldKind::Text,
                    value: String::new(),
                    required: true,
                })
                .collect(),
            };
        }
        (AppCommand::CreateNamedNote, Some(note)) => backend.run_named_note(app, note),
        (_, Some(_)) => return PluginActionOutcome::Error("Invalid note command".into()),
        (operation, None) => backend.run_app_command(app, operation),
    };
    match result {
        Ok(()) => PluginActionOutcome::Done {
            hide_overlay: true,
            hud: None,
            toast: None,
        },
        Err(error) => PluginActionOutcome::Error(error.to_string()),
    }
}
