use super::*;

pub const ID: &str = "builtin.connections";
/// Slots are scoped to a random, single-view row key. Never encode account
/// identifiers, destinations or clipboard contents in an action ID.
pub const PRIVATE_ACTION_SLOTS: [&str; 6] =
    ["choose", "secondary", "slot2", "slot3", "slot4", "slot5"];

pub fn private_action(slot: &'static str, title: &'static str) -> ActionNode {
    ActionNode {
        id: ActionId(slot.into()),
        title: title.into(),
        shortcut: match slot {
            "choose" => Some("Enter".into()),
            "secondary" => Some("Mod+Enter".into()),
            _ => None,
        },
        destructive: false,
        section: None,
    }
}

pub struct Connections(pub Vec<(&'static str, &'static str)>);

impl BuiltinPlugin for Connections {
    fn manifest(&self) -> PluginManifest {
        builtin_manifest(
            ID,
            "Connections",
            "Private account views",
            self.root_items()
                .into_iter()
                .map(|r| CommandContribution {
                    id: r.stable_key.command_id().unwrap().into(),
                    title: r.title,
                    subtitle: r.subtitle,
                    mode: CommandMode::View,
                    keywords: r.keywords,
                    prefix: None,
                    interval_secs: None,
                    arguments: vec![],
                    preferences: vec![],
                })
                .collect(),
        )
    }
    fn root_items(&self) -> Vec<CatalogEntry> {
        std::iter::once(("manage", "Manage Connections"))
            .chain(self.0.iter().copied())
            .map(|(id, title)| CatalogEntry {
                stable_key: StableCommandKey::new(ID, id),
                plugin_id: PluginId::new(ID),
                title: title.into(),
                subtitle: Some("Accounts and permissions · Private view".into()),
                keywords: vec!["connections".into(), "accounts".into(), id.into()],
                icon: IconSpec::Symbol("settings".into()),
                category: "Settings".into(),
                priority: 3,
                actions: vec![ActionNode {
                    id: ActionId("connections".into()),
                    title: "Open".into(),
                    shortcut: Some("Enter".into()),
                    destructive: false,
                    section: None,
                }],
                payload: BTreeMap::new(),
            })
            .collect()
    }
    fn execute(
        &self,
        _: &StableCommandKey,
        _: &str,
        _: &BTreeMap<String, String>,
        _: Option<&str>,
    ) -> PluginActionOutcome {
        PluginActionOutcome::Error("Open Connections in the launcher".into())
    }
}
