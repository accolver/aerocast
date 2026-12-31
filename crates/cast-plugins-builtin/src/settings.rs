//! Keyboard-first, grouped editor for AeroCast and provider preferences.
use super::*;
use cast_calc::currency;
use cast_plugin_api::ListSearchResult;
use cast_protocol::appearance::{self, COLORS, PRESETS};
use toml_edit::{DocumentMut, Item, Table, Value};
mod appearance_controls;
mod clipboard_snippets;
mod diagnostics;
mod integrations;
mod launcher;
pub(super) mod media;

const ID: &str = "builtin.settings";
const HINT: &str = "Find a setting, or type “currency EUR” or “max results 30”";

struct Settings {
    setup: diagnostics::Setup,
    launcher: launcher::Controls,
    profile: cast_platform::OsProfile,
    family: &'static str,
    options: Vec<Setting>,
    appearance: Appearance,
    backups: sync::Controls,
    media: media::Preferences,
    integrations: integrations::Preferences,
    providers: BTreeMap<String, Provider>,
}

struct Provider {
    name: String,
    description: String,
    enabled: bool,
    active: bool,
}

struct Setting {
    path: &'static str,
    title: &'static str,
    kind: Kind,
}

enum Kind {
    Toggle(bool),
    Currency(String),
    MaxResults(usize),
    Limit(usize, usize, usize, &'static [usize], &'static str),
    Exclusions(Vec<String>, Vec<String>),
    Choice(String, &'static [&'static str]),
}

pub(super) fn plugin(
    config: &AeroCastConfig,
    backend: Arc<dyn PlatformBackend>,
    providers: &[Box<dyn BuiltinPlugin>],
) -> Box<dyn BuiltinPlugin> {
    Box::new(Settings {
        setup: diagnostics::Setup::new(config, backend.profile()),
        launcher: launcher::Controls::new(config),
        appearance: Appearance::new(config),
        backups: sync::Controls::new(config, backend.clone()),
        media: media::Preferences::new(config, backend.profile()),
        integrations: integrations::Preferences::new(config),
        profile: backend.profile(),
        family: backend.profile().family(),
        providers: providers
            .iter()
            .map(|p| {
                let manifest = p.manifest();
                let id = manifest.id.as_str();
                let enabled = config.is_plugin_enabled(id);
                (
                    id.to_owned(),
                    Provider {
                        name: manifest.name,
                        description: manifest.description,
                        enabled,
                        active: enabled,
                    },
                )
            })
            .collect(),
        options: vec![
            Setting {
                path: "general.start-at-login",
                title: "Open at Login",
                kind: Kind::Toggle(config.general.start_at_login),
            },
            Setting {
                path: "general.show-tray-icon",
                title: if cfg!(target_os = "macos") {
                    "Show in Menu Bar"
                } else {
                    "Show Tray Icon"
                },
                kind: Kind::Toggle(config.general.show_tray_icon),
            },
            #[cfg(target_os = "macos")]
            Setting {
                path: "general.display",
                title: "Launcher Display",
                kind: Kind::Choice(
                    match config.general.display {
                        cast_config::LauncherDisplay::Primary => "primary",
                        cast_config::LauncherDisplay::Pointer => "pointer",
                    }
                    .into(),
                    &["primary", "pointer"],
                ),
            },
            Setting {
                path: "general.dismiss-on-blur",
                title: "Dismiss on Blur",
                kind: Kind::Toggle(config.general.dismiss_on_blur),
            },
            Setting {
                path: "general.show-hyper",
                title: "Show Hyper in Shortcuts",
                kind: Kind::Toggle(config.general.show_hyper),
            },
            #[cfg(target_os = "macos")]
            Setting {
                path: "general.auto-switch-input-source",
                title: "Switch Keyboard Input Source",
                kind: Kind::Toggle(config.general.auto_switch_input_source),
            },
            Setting {
                path: "general.navigation-mode",
                title: "Keyboard Navigation",
                kind: Kind::Choice(
                    config.general.navigation_mode.as_str().into(),
                    &cast_config::NavigationMode::CHOICES,
                ),
            },
            Setting {
                path: "general.escape-behavior",
                title: "Escape in Main Search",
                kind: Kind::Choice(
                    match config.general.escape_behavior {
                        cast_config::EscapeBehavior::Clear => "clear",
                        cast_config::EscapeBehavior::Hide => "hide",
                    }
                    .into(),
                    &["clear", "hide"],
                ),
            },
            Setting {
                path: "general.page-navigation",
                title: "Page Navigation",
                kind: Kind::Toggle(config.general.page_navigation),
            },
            Setting {
                path: "general.clear-query-after-hide-secs",
                title: "Clear Search After Hiding",
                kind: Kind::Limit(
                    config.general.clear_query_after_hide_secs as usize,
                    0,
                    86400,
                    &[0, 15, 30, 60, 90, 300, 900],
                    "Seconds to remember the query. Choose 0 to clear it immediately.",
                ),
            },
            Setting {
                path: "search.search-history",
                title: "Search History",
                kind: Kind::Toggle(config.search.search_history),
            },
            Setting {
                path: "search.include-files",
                title: "Include Files in Root Search",
                kind: Kind::Toggle(config.search.include_files),
            },
            Setting {
                path: "search.include-contacts",
                title: "Include Contacts in Root Search",
                kind: Kind::Toggle(config.search.include_contacts),
            },
            Setting {
                path: "search.sensitivity",
                title: "Root Search Sensitivity",
                kind: Kind::Choice(
                    config.search.sensitivity.clone(),
                    &["low", "medium", "high"],
                ),
            },
            Setting {
                path: "search.default-currency",
                title: "Default Currency",
                kind: Kind::Currency(config.search.default_currency.clone()),
            },
            Setting {
                path: "search.currency-refresh",
                title: "Exchange Rate Refresh",
                kind: Kind::Choice(
                    config.search.currency_refresh.clone(),
                    &["off", "manual", "daily"],
                ),
            },
            Setting {
                path: "search.max-results",
                title: "Max Results",
                kind: Kind::MaxResults(config.search.max_results),
            },
            Setting {
                path: "search.show-calculator",
                title: "Show Calculator",
                kind: Kind::Toggle(config.search.show_calculator),
            },
        ]
        .into_iter()
        .chain(clipboard_snippets::rows(config, backend.profile()))
        .collect(),
    })
}

pub(super) fn action(id: &str, title: &str) -> ActionNode {
    ActionNode {
        id: ActionId(id.into()),
        title: title.into(),
        shortcut: None,
        destructive: false,
        section: None,
    }
}

pub(super) fn open_config() -> PluginActionOutcome {
    match config_edit::config_path()
        .and_then(|path| std::path::absolute(path).map_err(|e| e.to_string()))
    {
        Ok(path) => PluginActionOutcome::OpenTarget {
            target: path.to_string_lossy().into_owned(),
            hide_overlay: true,
        },
        Err(e) => PluginActionOutcome::Error(e),
    }
}

pub(super) fn copy_text(text: &str, hud: &str) -> PluginActionOutcome {
    PluginActionOutcome::CopyToClipboard {
        text: text.into(),
        concealed: false,
        hud: Some(hud.into()),
        hide_overlay: true,
    }
}

pub(super) fn entry(title: &str, subtitle: &str, mut actions: Vec<ActionNode>) -> CatalogEntry {
    actions[0].shortcut = Some("Enter".into());
    CatalogEntry {
        plugin_id: PluginId::new(ID),
        stable_key: StableCommandKey::new(ID, "search"),
        title: title.into(),
        subtitle: Some(subtitle.into()),
        keywords: vec!["preferences".into(), "config".into(), "settings".into()],
        category: "Command".into(),
        priority: 10,
        icon: IconSpec::Symbol("settings".into()),
        actions,
        payload: BTreeMap::new(),
    }
}

fn command() -> CatalogEntry {
    let mut command = entry(
        "AeroCast Settings",
        HINT,
        vec![
            action("search", "Edit Settings"),
            action("open", "Open Config File"),
            action("toggle-desktop-widgets", "Toggle Desktop Widgets"),
            action("toggle-auto-join", "Toggle Auto-Join Meetings"),
        ],
    );
    command
        .actions
        .extend(cast_protocol::AppMenuEntry::LINKS.map(|link| action(link.action(), link.label())));
    command
}

struct Appearance {
    preset: &'static appearance::Preset,
    prefs: BTreeMap<String, String>,
    enabled: bool,
}

const OPACITY_TITLE: &str = "Background Opacity";

fn exact_label(query: &str, title: &str) -> bool {
    let mut words = query.split_whitespace();
    title.split_whitespace().all(|word| {
        words.next().is_some_and(|q| q.eq_ignore_ascii_case(word))
    }) && words.next().is_none()
}

fn matches_appearance(query: &str, key: &str, title: &str, aliases: &str) -> bool {
    let index = format!("appearance {title} {key} {aliases}").to_ascii_lowercase();
    query.split_whitespace().all(|word| {
        index.contains(word)
            || word.strip_prefix("theme.").is_some_and(|k| key.starts_with(k))
            || (key != "preset" && word.starts_with("plugins.")
                && word == format!("plugins.\"{}\".preferences.{key}", themes::ID))
    })
}

// Only recognize value-shaped suffixes. A second search word isn't an edit.
fn appearance_edit(query: &str) -> Option<(&str, &str)> {
    let (name, value) = query.rsplit_once(char::is_whitespace)?;
    let name = name.trim_end();
    let key = name.strip_prefix("theme.").unwrap_or(name);
    if key == "opacity" || name.eq_ignore_ascii_case(OPACITY_TITLE) {
        return value.starts_with(|c: char| c.is_ascii_digit() || c == '%')
            .then_some(("opacity", value));
    }
    if COLORS.contains(&key)
        && (value.starts_with('#') || value.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Some((key, value));
    }
    None
}

impl Appearance {
    fn new(config: &AeroCastConfig) -> Self {
        Self {
            preset: appearance::lookup(&config.general.theme),
            prefs: config
                .plugin_overrides
                .get(themes::ID)
                .map(|p| p.preferences.clone())
                .unwrap_or_default(),
            enabled: config.is_plugin_enabled(themes::ID),
        }
    }

    fn rows(&self, query: &str) -> Vec<CatalogEntry> {
        let mut rows = Vec::new();
        let custom = self.enabled && COLORS.iter().any(|k| self.prefs.contains_key(*k));
        let follow = self.enabled && self.prefs.get("follow-system").is_some_and(|s| s == "on");
        let appearance_row =
            |field: &str, title: &str, hint: &str, current: String, actions: Vec<ActionNode>| {
                let mut row = entry(title, hint, actions);
                if matches!(field, "preset" | "light-theme" | "dark-theme") {
                    // Enter applies the focused choice, not always the first one.
                    row.actions[0].shortcut = None;
                    let saved = match field {
                        "preset" if follow || custom => None,
                        "preset" => Some(self.preset),
                        _ => Some(appearance::system_preset(&self.prefs, field == "light-theme")),
                    };
                    if let Some(preset) = saved {
                        row.payload.insert("current-action".into(), format!("{field}:{}", preset.id));
                    }
                }
                row.payload.insert("group".into(), "Appearance".into());
                row.payload.insert("current".into(), current);
                row.payload
                    .insert("setting".into(), format!("theme.{field}"));
                row
            };
        let mut push = |key: &str, title: &str, hint: &str, current, actions: Vec<ActionNode>| {
            if !actions.is_empty() {
                rows.push(appearance_row(key, title, hint, current, actions));
            }
        };
        let matches = |key: &str, title: &str, aliases: &str| {
            matches_appearance(query, key, title, aliases)
        };
        let edit = appearance_edit(query);
        let mut presets = Vec::new();
        for p in PRESETS {
            let mode = if p.light { "Light" } else { "Dark" };
            if !matches(
                "preset", "Theme", &format!("general.theme {} {} {}", p.name, p.id, mode),
            ) {
                continue;
            }
            let mut a = action(&format!("preset:{}", p.id), p.name);
            a.section = Some(mode.into());
            presets.push(a);
        }
        push(
            "preset",
            "Theme",
            if follow {
                "Choose a fixed theme to stop following the system."
            } else if custom {
                "Presets reset custom colors."
            } else {
                "Choose a light or dark palette."
            },
            if follow {
                "System".into()
            } else if custom {
                format!("Custom · {}", self.preset.name)
            } else {
                self.preset.name.into()
            },
            presets,
        );
        if !self.enabled {
            return rows;
        }
        self.window_controls(matches, &mut push);
        let glass = self.prefs.get("glass").is_some_and(|v| v == "on");
        let opacity = self
            .prefs
            .get("opacity")
            .and_then(|s| appearance::opacity(s))
            .unwrap_or(if glass { 70 } else { 100 });
        if matches("glass", "Glass", "blur transparency") {
            let toggle = if glass {
                action("glass:off", "Turn Off")
            } else {
                action("glass:on", "Turn On")
            };
            push(
                "glass",
                "Glass",
                "Blur behind the launcher where supported.",
                if glass { "On" } else { "Off" }.into(),
                vec![toggle],
            );
        }
        let alpha = |n| action(&format!("opacity:{n}"), &format!("{n}%"));
        let choices = if matches("opacity", OPACITY_TITLE, "transparency") {
            [100, 95, 90, 85, 80, 70, 60, 50, 40]
                .into_iter()
                .map(alpha)
                .collect()
        } else {
            edit
                .filter(|(key, _)| *key == "opacity")
                .map(|(_, value)| value)
                .and_then(|s| appearance::opacity(s.strip_suffix('%').unwrap_or(s)))
                .map(alpha)
                .into_iter()
                .collect()
        };
        push(
            "opacity",
            OPACITY_TITLE,
            "Choose a value or type “opacity 87” (40–100).",
            format!("{opacity}%"),
            choices,
        );
        for (field, fallback) in COLORS.into_iter().zip(self.preset.colors) {
            let current = self
                .prefs
                .get(field)
                .and_then(|s| appearance::color(s))
                .unwrap_or(fallback);
            let mut title = field.to_string();
            title[..1].make_ascii_uppercase();
            let (color_action, preview) = if matches(field, &title, "custom colors hex") {
                (action(&format!("edit-color:{field}"), "Edit Hex Color"), None)
            } else if let Some((key, value)) = edit
                && key == field
            {
                let value = value.strip_prefix('#').unwrap_or(value);
                if value.len() != 6 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
                    continue;
                }
                let hex = format!("#{value}").to_ascii_uppercase();
                (action(&format!("{field}:{hex}"), &format!("Apply {hex}")), Some(hex))
            } else {
                continue;
            };
            let hint = match field {
                "background" => "Launcher surface",
                "text" => "Titles and primary text",
                "muted" => "Descriptions and keyboard hints",
                "border" => "Outlines and dividers",
                "panel" => "Menus, dialogs and controls",
                "selection" => "Highlighted rows",
                _ => "Badges, switches and highlights",
            };
            let mut row = appearance_row(field, &title, hint, format!("#{current:06X}"), vec![color_action]);
            if let Some(hex) = preview {
                row.payload.insert("preview".into(), hex);
            }
            rows.push(row);
        }
        rows
    }
}

impl Setting {
    fn value(&self, raw: &str) -> Result<Value, String> {
        match &self.kind {
            Kind::Toggle(_) => raw.parse::<bool>().ok().map(Value::from),
            Kind::Currency(_) => currency::lookup(raw).map(|c| Value::from(c.code)),
            Kind::MaxResults(_) => raw
                .parse::<i64>()
                .ok()
                .filter(|n| (5..=200).contains(n))
                .map(Value::from),
            Kind::Choice(_, choices) => choices.contains(&raw).then(|| Value::from(raw)),
            Kind::Limit(_, min, max, ..) => raw
                .parse::<usize>()
                .ok()
                .filter(|n| (*min..=*max).contains(n))
                .map(|n| Value::from(n as i64)),
            Kind::Exclusions(..) => None,
        }
        .ok_or_else(|| format!("Invalid value for {}", self.path))
    }

    fn row(&self, query: &str) -> Option<CatalogEntry> {
        let group = match self.path {
            "general.navigation-mode"
            | "general.escape-behavior"
            | "general.page-navigation"
            | "general.show-hyper"
            | "general.auto-switch-input-source" => "Keyboard",
            "general.clear-query-after-hide-secs"
            | "search.include-files"
            | "search.include-contacts"
            | "search.sensitivity"
            | "search.max-results"
            | "search.search-history" => "Launcher",
            "search.currency-refresh" | "search.default-currency" | "search.show-calculator" => {
                "Calculator"
            }
            p if p.starts_with("general.") => "General",
            p if p.starts_with("clipboard.") => "Clipboard",
            p if p.starts_with("snippets.") => "Snippets",
            _ => "Search & Calculator",
        };
        let base_label = format!("{} {} {group}", self.title, self.path).to_lowercase();
        let matches_base = |text: &str| text.split_whitespace().all(|word| base_label.contains(word));
        let matches_choice_label = |text: &str| {
            let Kind::Choice(_, choices) = &self.kind else {
                return false;
            };
            !text.is_empty()
                && text.split_whitespace().all(|word| {
                    base_label.contains(word) || choices.iter().any(|c| c.contains(word))
                })
        };
        let (filter, input) = if matches_base(query) {
            (query, "")
        } else if matches!(self.kind, Kind::Exclusions(..))
            && let Some((filter, _)) = query.split_once(" +")
        {
            (filter, &query[filter.len() + 1..])
        } else if let Some((filter, input)) = query.rsplit_once(' ')
            && matches_base(filter)
        {
            (filter, input)
        } else if matches_choice_label(query) {
            (query, "")
        } else {
            query.rsplit_once(' ').unwrap_or(("", query))
        };
        if !matches_base(filter) && !matches_choice_label(filter) {
            return None;
        }
        let set = |v: &str| action(&format!("set:{v}"), &format!("Set to {v}"));
        let (current, hint, actions) = match &self.kind {
            Kind::Toggle(on) if input.is_empty() => (
                if *on { "On" } else { "Off" }.into(),
                match self.path {
                    "general.start-at-login" => {
                        "Start AeroCast in the background when you sign in."
                    }
                    "general.show-tray-icon" if cfg!(target_os = "macos") => {
                        "Access AeroCast from the menu bar."
                    }
                    "general.show-tray-icon" => "Keep AeroCast in the system tray.",
                    "general.dismiss-on-blur" => "Hide the launcher when it loses focus.",
                    "general.show-hyper" => {
                        "Display Mod+Ctrl+Alt+Shift as Hyper without remapping keys."
                    }
                    "general.auto-switch-input-source" => {
                        "Use an ASCII-capable keyboard in AeroCast and restore your input source on exit."
                    }
                    "general.page-navigation" => {
                        "Move through results and actions with Page Up and Page Down."
                    }
                    "search.search-history" => {
                        "Press ↑ in an empty launcher to recall the last app or command prefix. Cleared on lock."
                    }
                    "search.include-files" => "Show matching files alongside apps and commands.",
                    "search.include-contacts" => {
                        "Include up to five matching local contacts as you type."
                    }
                    "search.show-calculator" => "Show calculation results as you type.",
                    "clipboard.enabled" => "Save copied items for later use.",
                    "clipboard.allow-unknown-source" => {
                        "Allow copies without a verified source, including Wayland and macOS."
                    }
                    "clipboard.auto-ocr" => "Read text in new clipboard images with macOS Vision.",
                    "clipboard.recognize-types" => {
                        "Show icons and details for links, colors and file paths."
                    }
                    "snippets.auto-expand" => "Expand typed keywords in the launcher search box.",
                    "snippets.paste-on-expand" => "Paste when possible. Turn off to always copy.",
                    _ => self.path,
                },
                vec![action(
                    &format!("set:{}", !on),
                    if *on { "Turn Off" } else { "Turn On" },
                )],
            ),
            Kind::Currency(code) => (
                code.clone(),
                "Choose a currency or type “currency EUR”.",
                currency::ALL
                    .iter()
                    .filter(|c| {
                        c.code != code.as_str() && c.code.to_ascii_lowercase().starts_with(input)
                    })
                    .map(|c| set(c.code))
                    .collect(),
            ),
            Kind::Limit(n, _, _, presets, hint) => {
                let actions = if input.is_empty() {
                    presets
                        .iter()
                        .filter(|v| *v != n && self.value(&v.to_string()).is_ok())
                        .map(|v| set(&v.to_string()))
                        .collect()
                } else {
                    if filter.is_empty() {
                        return None;
                    }
                    self.value(input).ok()?;
                    vec![set(input)]
                };
                (n.to_string(), *hint, actions)
            }
            Kind::Exclusions(apps, blocked) => {
                if filter.is_empty() && !input.is_empty() {
                    return None;
                }
                clipboard_snippets::exclusions(self.path, apps, blocked, input)?
            }
            Kind::MaxResults(n) => {
                let choices = if input.is_empty() {
                    [10, 25, 50, 100, 200]
                        .into_iter()
                        .filter(|v| v != n)
                        .map(|v| set(&v.to_string()))
                        .collect()
                } else {
                    self.value(input).ok()?;
                    vec![set(input)]
                };
                (
                    n.to_string(),
                    "Type “max results 37” for a limit of 5–200.",
                    choices,
                )
            }
            Kind::Choice(current, choices) => (
                current.clone(),
                match self.path {
                    "general.navigation-mode" => {
                        "Vim: Ctrl+H/J/K/L · Emacs: Ctrl+B/F/P/N · Both enables both sets."
                    }
                    "general.escape-behavior" => {
                        "Clear the search first or hide the launcher immediately."
                    }
                    "general.display" => {
                        "Open on the primary display or the one under the pointer."
                    }
                    "search.currency-refresh" => "Choose when to update exchange rates.",
                    "search.sensitivity" => {
                        "Low includes descriptions. Medium uses fuzzy matching. High requires literal text."
                    }
                    "clipboard.default-action" => "Copy or paste when you select a history item.",
                    "snippets.expand-trigger" => {
                        "Delimiter waits for Space. Immediate uses the final keyword character."
                    }
                    "snippets.word-boundary" => {
                        "Match the whole query, a word after punctuation or space, or any suffix."
                    }
                    _ => self.path,
                },
                choices
                    .iter()
                    .copied()
                    .filter(|v| *v != current.as_str() && v.starts_with(input))
                    .map(set)
                    .collect(),
            ),
            _ => return None,
        };
        actions.first()?;
        let mut row = entry(self.title, hint, actions);
        if input.is_empty() {
            row.actions
                .push(action("reset-setting", "Reset to Inherited Value"));
        }
        row.actions.push(action("copy-setting", "Copy Setting Key"));
        row.payload.insert("group".into(), group.into());
        row.payload.insert("current".into(), current);
        row.payload.insert("setting".into(), self.path.into());
        Some(row)
    }

    fn write(&self, doc: &mut DocumentMut, family: &str, value: Value) -> Result<(), String> {
        write_preference(doc, family, self.path, value)
    }
}

fn write_preference(
    doc: &mut DocumentMut,
    family: &str,
    path: &str,
    mut value: Value,
) -> Result<(), String> {
    let (section, key) = path.split_once('.').expect("static setting path");
    // Respect the effective OS layer, without creating redundant overrides.
    let root = doc.as_item_mut();
    let layer = if root
        .get("os")
        .and_then(|os| os.get(family))
        .and_then(|os| os.get(section))
        .and_then(|table| table.get(key))
        .is_some()
    {
        &mut root["os"][family]
    } else {
        root
    };
    let group = layer
        .as_table_like_mut()
        .ok_or("Invalid config layer")?
        .entry(section)
        .or_insert(Item::Table(Table::new()));
    let table = group
        .as_table_like_mut()
        .ok_or_else(|| format!("Expected a table at {section}"))?;
    if let Some(old) = table.get_mut(key) {
        let old = old
            .as_value_mut()
            .filter(|v| v.is_array() == value.is_array() && !v.is_inline_table())
            .ok_or_else(|| format!("Unexpected value type at {path}"))?;
        *value.decor_mut() = old.decor().clone();
        *old = value;
    } else {
        table.insert(key, Item::Value(value));
    }
    Ok(())
}

fn reset_search_history(query: &str) -> Option<CatalogEntry> {
    if !query
        .split_whitespace()
        .all(|word| "launcher reset clear search history".contains(word))
    {
        return None;
    }
    let mut row = entry(
        "Reset Search History",
        "Forget the last saved search.",
        vec![action("reset-search-history", "Clear Search History")],
    );
    row.payload.insert("group".into(), "Launcher".into());
    row.payload
        .insert("setting".into(), "search.reset-history".into());
    Some(row)
}

fn set_enabled(doc: &mut DocumentMut, family: &str, id: &str, enabled: bool) -> Result<(), String> {
    let root = doc.as_item_mut();
    let override_exists = root
        .get("os")
        .and_then(|x| x.get(family))
        .and_then(|x| x.get("plugins"))
        .and_then(|x| x.get(id))
        .and_then(|x| x.get("enabled"))
        .is_some();
    let mut layer = if override_exists {
        &mut root["os"][family]
    } else {
        root
    };
    for key in ["plugins", id] {
        let inline = layer.is_inline_table();
        layer = layer
            .as_table_like_mut()
            .ok_or("Invalid plugin table")?
            .entry(key)
            .or_insert_with(|| {
                if inline {
                    toml_edit::value(toml_edit::InlineTable::new())
                } else {
                    toml_edit::table()
                }
            });
    }
    let table = layer.as_table_like_mut().ok_or("Invalid plugin table")?;
    let mut value = Value::from(enabled);
    if let Some(old) = table.get("enabled").and_then(Item::as_value) {
        *value.decor_mut() = old.decor().clone();
    }
    table.insert("enabled", Item::Value(value));
    Ok(())
}

impl Settings {
    fn setting_path_for_key<'a>(&self, key: &'a StableCommandKey) -> Option<&'a str> {
        if key.plugin_id() != Some(ID) {
            return None;
        }
        let path = key.command_id()?.strip_prefix("setting:")?;
        self.options
            .iter()
            .any(|option| option.path == path)
            .then_some(path)
    }

    fn execute_setting_action(&self, setting: &Setting, action: &str) -> PluginActionOutcome {
        if action == "copy-setting" {
            return copy_text(setting.path, "Copied setting key");
        }
        if action == "reset-setting" {
            let (section, key) = setting.path.split_once('.').expect("known setting");
            return config_edit::edit_config_for(self.profile, |doc| {
                shortcuts::reset(doc, self.family, section, key)
            });
        }
        if let Kind::Exclusions(apps, blocked) = &setting.kind {
            return config_edit::edit_config_for(self.profile, |doc| {
                clipboard_snippets::edit_apps(doc, self.family, setting.path, apps, blocked, action)
            });
        }
        let Some(raw) = action.strip_prefix("set:") else {
            return PluginActionOutcome::Error("Unknown settings action".into());
        };
        match setting.value(raw) {
            Ok(value) => config_edit::edit_config_for(self.profile, |doc| {
                setting.write(doc, self.family, value)
            }),
            Err(e) => PluginActionOutcome::Error(e),
        }
    }
}

impl BuiltinPlugin for Settings {
    fn register_extension_setting(
        &mut self,
        manifest: &PluginManifest,
        enabled: bool,
        active: bool,
    ) {
        self.providers.insert(
            manifest.id.as_str().to_owned(),
            Provider {
                name: manifest.name.clone(),
                description: manifest.description.clone(),
                enabled,
                active,
            },
        );
    }

    fn set_shortcut_targets(&mut self, targets: &mut dyn Iterator<Item = &CatalogEntry>) {
        self.launcher.index(targets);
    }

    fn manifest(&self) -> PluginManifest {
        let root = command();
        builtin_manifest(
            ID,
            "AeroCast Settings",
            HINT,
            vec![CommandContribution {
                id: "search".into(),
                title: root.title,
                subtitle: root.subtitle,
                mode: CommandMode::View,
                keywords: root.keywords,
                prefix: None,
                interval_secs: None,
                arguments: vec![],
                preferences: vec![],
            }],
        )
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        let mut items = vec![command()];
        for option in &self.options {
            let Some(mut row) = option.row("") else {
                continue;
            };
            let group = row
                .payload
                .get("group")
                .cloned()
                .unwrap_or_else(|| "Settings".into());
            let current = row.payload.get("current").cloned().unwrap_or_default();
            row.stable_key = StableCommandKey::new(ID, &format!("setting:{}", option.path));
            row.subtitle = Some(if current.is_empty() {
                format!("AeroCast Settings · {group}")
            } else {
                format!("AeroCast Settings · {group} · {current}")
            });
            row.category = "Settings".into();
            row.priority = -5;
            row.keywords.push(group.to_ascii_lowercase());
            row.keywords.push(option.path.into());
            if let Kind::Choice(_, choices) = &option.kind {
                for &choice in *choices {
                    row.keywords.push(choice.into());
                }
            }
            match &option.kind {
                Kind::Toggle(_) => {
                    row.actions.retain(|a| a.id.0.starts_with("set:"));
                    row.actions
                        .push(action("search", "Open in AeroCast Settings"));
                }
                Kind::Choice(_, _) => {
                    row.actions.retain(|a| a.id.0.starts_with("set:"));
                    for act in &mut row.actions {
                        act.shortcut = None;
                    }
                    let mut open = action("search", "Open in AeroCast Settings");
                    open.shortcut = Some("Enter".into());
                    row.actions.insert(0, open);
                }
                _ => {
                    let mut open = action("search", "Open in AeroCast Settings");
                    open.shortcut = Some("Enter".into());
                    row.actions = vec![open];
                }
            }
            row.actions
                .push(action("reset-setting", "Reset to Inherited Value"));
            row.actions.push(action("copy-setting", "Copy Setting Key"));
            items.push(row);
        }
        items
    }

    fn search_placeholder(&self, key: &StableCommandKey, action: &str) -> Option<&'static str> {
        (action == "search"
            && (key == &StableCommandKey::new(ID, "search")
                || self.setting_path_for_key(key).is_some()))
        .then_some(HINT)
    }

    fn search_on_empty(&self) -> bool {
        true
    }

    fn search_list(
        &self,
        query: &str,
        _filter: Option<&str>,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<ListSearchResult, String> {
        let rows = self.search(query, limit, cancelled)?;
        let empty_state = if rows.is_empty() && self.appearance.enabled && limit > 0 && !cancelled() {
            appearance_edit(&query.trim().to_ascii_lowercase()).map(|(key, _)| {
                let (title, description) = if key == "opacity" {
                    (OPACITY_TITLE.to_owned(), "Enter a percentage from 40 to 100.")
                } else {
                    (format!("Edit {key}"), "Enter six hex digits, for example #7AA2F7.")
                };
                cast_protocol::EmptyState { title, description: description.into() }
            })
        } else {
            None
        };
        Ok(ListSearchResult { rows, empty_state })
    }

    fn search(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        let media_query = query.trim();
        let query = query.trim().to_ascii_lowercase();
        if cancelled() || limit == 0 {
            return Ok(Vec::new());
        }
        if launcher::browse_mode(&query).is_some() {
            return Ok(self.launcher.rows(&query, self.family, limit));
        }
        let (general, other) = self.options.split_at(
            self.options
                .partition_point(|s| s.path.starts_with("general.")),
        );
        let mut rows = self
            .setup
            .row(&query)
            .into_iter()
            .chain(general.iter().filter_map(|option| option.row(&query)))
            .chain(self.appearance.rows(&query))
            .chain(self.launcher.rows(&query, self.family, limit))
            .chain(other.iter().filter_map(|option| option.row(&query)))
            .chain(reset_search_history(&query))
            .chain(self.media.rows(media_query))
            .chain(self.integrations.rows(&query))
            .chain(self.backups.rows(&query))
            .take_while(|_| !cancelled())
            .collect::<Vec<_>>();
        for (
            id,
            Provider {
                name,
                description,
                enabled,
                active,
            },
        ) in &self.providers
        {
            if cancelled() {
                break;
            }
            let label = format!("plugins {name} {id}").to_lowercase();
            if !query.split_whitespace().all(|q| label.contains(q)) {
                continue;
            }
            let verb = if *enabled { "Disable" } else { "Enable" };
            let mut actions = vec![action("toggle-plugin", verb)];
            if self.launcher.has_commands(id) {
                actions.push(action(&format!("find-commands:{id}"), "Browse Commands"));
            }
            actions.push(action("provider-info", "View Plugin Info"));
            actions.push(action("open", "Configure Plugin in Config File"));
            actions.push(action("copy-provider", "Copy Plugin ID"));
            let hint = if *enabled && !*active {
                "Inactive · Check extension permissions and dependencies"
            } else if description.is_empty() {
                id
            } else {
                description
            };
            let mut row = entry(name, hint, actions);
            row.payload.insert("provider".into(), id.clone());
            row.payload.insert("group".into(), "Plugins".into());
            row.payload
                .insert("current".into(), if *enabled { "On" } else { "Off" }.into());
            rows.push(row);
        }
        if !cancelled() && "connections manage connections accounts permissions".contains(&query) {
            let mut row = entry("Connections", "Manage accounts and permissions", vec![action("connections", "Manage Connections")]);
            row.payload.insert("group".into(), "General".into());
            rows.push(row);
        }
        if !cancelled() && "advanced open config file".contains(&query) {
            let mut row = entry(
                "Open Config File",
                "Edit advanced settings",
                vec![action("open", "Open Config File")],
            );
            row.payload.insert("group".into(), "Advanced".into());
            rows.push(row);
        }
        // Multiple providers contribute to some sections. Preserve row order within
        // each section and group before core assigns positional payload IDs.
        launcher::group_rows(&mut rows);
        // Move the matching section first without splitting it into two sidebar entries.
        if !query.is_empty()
            && let Some(index) = rows.iter().position(|row| exact_label(&query, &row.title))
        {
            let group = rows[index].payload.get("group").cloned();
            rows.sort_by_key(|row| {
                let other = row.payload.get("group") != group.as_ref();
                (other, other || !exact_label(&query, &row.title))
            });
        }
        rows.truncate(limit);
        Ok(rows)
    }

    fn submit_form(
        &self,
        key: &StableCommandKey,
        values: &BTreeMap<String, String>,
        cancelled: &dyn Fn() -> bool,
    ) -> PluginActionOutcome {
        self.backups.submit(key, values, cancelled)
    }

    fn execute_cancellable(
        &self,
        key: &StableCommandKey,
        action: &str,
        payload: &BTreeMap<String, String>,
        query: Option<&str>,
        cancelled: &dyn Fn() -> bool,
    ) -> PluginActionOutcome {
        if action.starts_with("sync-") {
            return self.backups.execute(key, action, cancelled);
        }
        self.execute(key, action, payload, query)
    }

    fn execute(
        &self,
        key: &StableCommandKey,
        action: &str,
        payload: &BTreeMap<String, String>,
        _: Option<&str>,
    ) -> PluginActionOutcome {
        if action.starts_with("sync-") {
            return self.backups.execute(key, action, &|| false);
        }
        if let Some(path) = self.setting_path_for_key(key) {
            if action == "search" {
                return PluginActionOutcome::PushSearch {
                    placeholder: HINT.into(),
                };
            }
            if payload.get("setting").map(String::as_str) != Some(path) {
                return PluginActionOutcome::Error("Mismatched setting payload".into());
            }
            let Some(setting) = self.options.iter().find(|s| s.path == path) else {
                return PluginActionOutcome::Error("Unknown setting".into());
            };
            return self.execute_setting_action(setting, action);
        }
        if key != &StableCommandKey::new(ID, "search") {
            return PluginActionOutcome::Error("Unknown settings command".into());
        }
        if let Some(url) = cast_protocol::AppMenuEntry::LINKS
            .into_iter()
            .find(|link| link.action() == action)
            .and_then(|link| link.url())
        {
            return PluginActionOutcome::OpenTarget {
                target: url.into(),
                hide_overlay: true,
            };
        }
        if let Some(operation) = action.strip_prefix("launcher:") {
            return config_edit::edit_config_for(self.profile, |doc| {
                self.launcher.write(doc, self.family, operation, payload)
            });
        }
        match action {
            "diagnostics" => self.setup.report(self.profile, &self.providers, payload),
            "close-diagnostics" => PluginActionOutcome::Done {
                hide_overlay: false,
                hud: None,
                toast: None,
            },
            "toggle-desktop-widgets" | "toggle-auto-join" => config_edit::edit_config_for(self.profile, |doc| {
                self.integrations.toggle(doc, self.family, action)
            }),
            a if a.starts_with("integration:") => {
                config_edit::edit_config_for(self.profile, |doc| {
                    self.integrations.write(doc, self.family, payload, a)
                })
            }
            a if a.starts_with("set-media:") => config_edit::edit_config_for(self.profile, |doc| {
                media::write(doc, self.family, payload, a)
            }),
            "toggle-plugin" | "provider-info" | "copy-provider" => {
                let Some((id, provider)) = payload
                    .get("provider")
                    .and_then(|id| self.providers.get_key_value(id))
                else {
                    return PluginActionOutcome::Error("Unknown plugin".into());
                };
                if action == "copy-provider" {
                    return copy_text(id, "Copied plugin ID");
                }
                if action == "provider-info" {
                    return PluginActionOutcome::PushDetail {
                        title: provider.name.clone(),
                        markdown: provider.description.clone(),
                        metadata: vec![
                            ("Plugin ID".into(), id.clone()),
                            ("Enabled".into(), provider.enabled.to_string()),
                            ("Active".into(), provider.active.to_string()),
                        ],
                    };
                }
                config_edit::edit_config_for(self.profile, |doc| {
                    set_enabled(doc, self.family, id, !provider.enabled)
                })
            }
            "search" => PluginActionOutcome::PushSearch {
                placeholder: HINT.into(),
            },
            "open" => open_config(),
            _ => {
                if let Some(field) = payload
                    .get("setting")
                    .and_then(|s| s.strip_prefix("theme."))
                    && let Some((key, value)) = action.split_once(':')
                    && key == field
                    && (field == "preset"
                        || (self.appearance.enabled
                            && (matches!(
                                field,
                                "glass"
                                    | "opacity"
                                    | "follow-system"
                                    | "light-theme"
                                    | "dark-theme"
                                    | "window-mode"
                                    | "compact-favorites"
                                    | "interface-size"
                            ) || COLORS.contains(&field))))
                {
                    if let Err(e) = themes::validate(field, value) {
                        return PluginActionOutcome::Error(e);
                    }
                    return config_edit::edit_config_for(self.profile, |doc| {
                        themes::apply(doc, self.family, field, value)
                    });
                }
                let Some(setting) = self
                    .options
                    .iter()
                    .find(|s| payload.get("setting").is_some_and(|path| path == s.path))
                else {
                    return PluginActionOutcome::Error("Unknown setting".into());
                };
                self.execute_setting_action(setting, action)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cast_platform::{MockPlatformBackend, OsProfile};

    fn settings() -> Box<dyn BuiltinPlugin> {
        plugin(
            &AeroCastConfig::default_for_profile(OsProfile::LinuxX11),
            Arc::new(MockPlatformBackend::default()),
            &[],
        )
    }

    #[test]
    fn copy_setting_uses_the_registered_key_and_rejects_mismatched_rows() {
        let plugin = settings();
        let mut row = plugin
            .root_items()
            .into_iter()
            .find(|row| {
                row.payload
                    .get("setting")
                    .is_some_and(|key| key == "search.max-results")
            })
            .unwrap();
        assert!(
            matches!(plugin.execute(&row.stable_key, "copy-setting", &row.payload, None),
            PluginActionOutcome::CopyToClipboard { text, .. } if text == "search.max-results")
        );
        row.payload.insert("setting".into(), "other.key".into());
        assert!(matches!(
            plugin.execute(&row.stable_key, "copy-setting", &row.payload, None),
            PluginActionOutcome::Error(_)
        ));
    }

    #[test]
    fn plugin_toggle_respects_inline_tables_and_platform_overrides() {
        let mut doc =
            "plugins = {}\n[os.linux.plugins.\"builtin.notes\"]\nenabled = false # local\n"
                .parse()
                .unwrap();
        set_enabled(&mut doc, "linux", "builtin.notes", true).unwrap();
        set_enabled(&mut doc, "linux", "builtin.ai", false).unwrap();
        let text = doc.to_string();
        assert!(text.contains("true # local"));
        let config = AeroCastConfig::parse_for_profile(&text, OsProfile::LinuxX11).unwrap();
        assert!(config.is_plugin_enabled("builtin.notes"));
        assert!(!config.is_plugin_enabled("builtin.ai"));
    }

    #[test]
    fn navigation_choices_round_trip_and_reject_unknown_modes() {
        let profile = OsProfile::LinuxX11;
        let plugin = settings();
        let rows = plugin
            .search("keyboard navigation", 100, &|| false)
            .unwrap();
        let row = rows
            .iter()
            .find(|r| r.title == "Keyboard Navigation")
            .unwrap();
        assert_eq!(row.payload["current"], "default");
        assert_eq!(
            row.actions
                .iter()
                .filter(|a| a.id.0.starts_with("set:"))
                .count(),
            3
        );
        assert!(row.actions.iter().any(|a| a.id.0 == "reset-setting"));
        for name in cast_config::NavigationMode::CHOICES {
            let text = format!("[general]\nnavigation-mode = '{name}'");
            let config = AeroCastConfig::parse_for_profile(&text, profile).unwrap();
            assert_eq!(config.general.navigation_mode.as_str(), name);
        }
        assert!(
            AeroCastConfig::parse_for_profile("[general]\nnavigation-mode = 'unknown'", profile)
                .is_err()
        );

        // Searching "vim" or "emacs" must always find Keyboard Navigation with all
        // alternative choices (so it renders as a dropdown), regardless of current mode.
        for current in cast_config::NavigationMode::CHOICES {
            let cfg = AeroCastConfig::parse_for_profile(
                &format!("[general]\nnavigation-mode = '{current}'"),
                profile,
            )
            .unwrap();
            let p = super::plugin(&cfg, Arc::new(MockPlatformBackend::default()), &[]);
            for query in ["vim", "emacs", "both"] {
                let hits = p.search(query, 100, &|| false).unwrap();
                let nav = hits
                    .iter()
                    .find(|r| r.title == "Keyboard Navigation")
                    .unwrap_or_else(|| {
                        panic!("query `{query}` missed Keyboard Navigation when mode=`{current}`")
                    });
                assert_eq!(nav.payload["current"], current);
                assert_eq!(
                    nav.actions
                        .iter()
                        .filter(|a| a.id.0.starts_with("set:"))
                        .count(),
                    3,
                    "query `{query}` when mode=`{current}` must expose all 3 alternatives for dropdown"
                );
            }
        }

        // Direct-typing "<setting> <choice>" still narrows to the typed choice.
        let direct = plugin.search("sensitivity high", 100, &|| false).unwrap();
        assert_eq!(direct[0].actions[0].id.0, "set:high");

        // Individual settings are also searchable from global root_items().
        let roots = plugin.root_items();
        assert_eq!(roots[0].title, "AeroCast Settings");
        let nav_root = roots
            .iter()
            .find(|r| r.title == "Keyboard Navigation")
            .expect("Keyboard Navigation must be exposed in root_items");
        assert!(nav_root.keywords.iter().any(|k| k == "vim"));
        assert!(nav_root.keywords.iter().any(|k| k == "emacs"));
        assert_eq!(nav_root.actions[0].id.0, "search");
        assert_eq!(
            plugin.search_placeholder(&nav_root.stable_key, "search"),
            Some(HINT)
        );
        assert!(matches!(
            plugin.execute(&nav_root.stable_key, "search", &nav_root.payload, None),
            PluginActionOutcome::PushSearch { .. }
        ));

        // Forged cross-plugin keys, unknown settings, mismatched payloads, and
        // non-setting actions on `setting:*` keys are rejected.
        let forged = StableCommandKey::new("evil.plugin", "setting:general.navigation-mode");
        assert!(matches!(
            plugin.execute(&forged, "search", &nav_root.payload, None),
            PluginActionOutcome::Error(_)
        ));
        let bogus = StableCommandKey::new(ID, "setting:general.nonexistent");
        assert!(matches!(
            plugin.execute(&bogus, "search", &nav_root.payload, None),
            PluginActionOutcome::Error(_)
        ));
        let wrong_payload = BTreeMap::from([("setting".into(), "search.sensitivity".into())]);
        assert!(matches!(
            plugin.execute(&nav_root.stable_key, "set:high", &wrong_payload, None),
            PluginActionOutcome::Error(_)
        ));
        assert!(matches!(
            plugin.execute(&nav_root.stable_key, "open", &nav_root.payload, None),
            PluginActionOutcome::Error(_)
        ));

        // launcher::Controls::index excludes builtin.settings:setting:* entries.
        let mut controls = launcher::Controls::new(&AeroCastConfig::default_for_profile(profile));
        controls.index(&mut roots.iter());
        assert!(
            controls
                .rows("commands keyboard navigation", "linux", 50)
                .is_empty()
        );
    }

    #[test]
    fn search_history_defaults_off_and_has_a_separate_reset_action() {
        let rows = settings().search("search history", 100, &|| false).unwrap();
        let toggle = rows.iter().find(|r| r.title == "Search History").unwrap();
        assert_eq!(toggle.payload["current"], "Off");
        assert_eq!(toggle.actions[0].id.0, "set:true");
        let reset = rows
            .iter()
            .find(|r| r.title == "Reset Search History")
            .unwrap();
        assert_eq!(reset.actions[0].id.0, "reset-search-history");
        assert_ne!(reset.payload["setting"], toggle.payload["setting"]);
    }

    #[test]
    fn theme_picker_reports_saved_ids_and_distinguishes_system_and_custom() {
        let mut config = AeroCastConfig::default_for_profile(OsProfile::LinuxX11);
        config.general.theme = "light".into();
        let mut appearance = Appearance::new(&config);
        appearance.enabled = true;
        appearance.prefs.insert("dark-theme".into(), "nord".into());
        let rows = appearance.rows("");
        for (key, id) in [
            ("theme.preset", "preset:light"),
            ("theme.light-theme", "light-theme:light"),
            ("theme.dark-theme", "dark-theme:nord"),
        ] {
            let row = rows.iter().find(|r| r.payload["setting"] == key).unwrap();
            assert_eq!(row.payload["current-action"], id);
            assert!(row.actions.iter().all(|a| a.shortcut.is_none()));
        }
        for key in ["follow-system", "background"] {
            appearance.prefs.insert(key.into(), "on".into());
            assert!(!appearance.rows("")[0].payload.contains_key("current-action"));
            appearance.prefs.remove(key);
        }
    }

    #[test]
    fn view_lists_current_values_and_filters_actions() {
        let plugin = settings();
        let root = plugin.root_items().remove(0);
        assert!(plugin.search_on_empty());
        assert_eq!(
            plugin.search_placeholder(&root.stable_key, "search"),
            Some(HINT)
        );
        let list = |query| plugin.search(query, 100, &|| false).unwrap();
        let rows = list("");
        assert!(
            rows.iter()
                .any(|r| r.title == "Default Currency" && r.payload["current"] == "USD")
        );
        assert!(
            rows.iter()
                .any(|r| r.title == "Max Results" && r.payload["current"] == "50")
        );
        assert_eq!(list("appearance")[0].payload["setting"], "theme.preset");
        assert_eq!(list("currency eur")[0].actions[0].id.0, "set:EUR");
        assert_eq!(list("max results 37")[0].actions[0].id.0, "set:37");
        assert_eq!(list("config")[0].actions[0].id.0, "open");
        assert!(list("max results 201").is_empty());
        assert!(plugin.search("", 10, &|| true).unwrap().is_empty());
        assert_eq!(plugin.search("", 2, &|| false).unwrap().len(), 2);
    }

    #[test]
    fn setting_lookup_prefers_command_labels_over_browse_syntax() {
        let mut plugin = settings();
        let mut target = command();
        target.plugin_id = PluginId::new("builtin.files");
        target.stable_key = StableCommandKey::new("builtin.files", "catalog");
        target.title = "Commands Catalog".into();
        plugin.set_shortcut_targets(&mut std::iter::once(&target));
        for (query, action) in [
            ("Fallback Commands", "find-fallback"),
            ("fallback   commands", "find-fallback"),
            ("fallback catalog", "launcher:add"),
        ] {
            let rows = plugin.search(query, 1, &|| false).unwrap();
            assert_eq!(rows.first().map(|r| r.actions[0].id.0.as_str()), Some(action), "{query}");
        }
    }

    #[test]
    fn setting_lookup_includes_conjunctions_in_displayed_names() {
        let rows = settings().search("Enable or Disable Commands", 1, &|| false).unwrap();
        assert_eq!(rows.first().map(|r| r.title.as_str()), Some("Enable or Disable Commands"));
    }

    #[test]
    fn setting_lookup_accepts_persisted_theme_keys() {
        let plugin = settings();
        for row in plugin.search("appearance", 100, &|| false).unwrap() {
            let key = &row.payload["setting"];
            let query = match key.as_str() {
                "theme.preset" => "general.theme".to_owned(),
                _ => format!("plugins.\"builtin.themes\".preferences.{}", &key["theme.".len()..]),
            };
            let rows = plugin.search(&query, 1, &|| false).unwrap();
            assert_eq!(rows.first().and_then(|r| r.payload.get("setting")), Some(key), "{query}");
        }
    }

    #[test]
    fn appearance_search_indexes_labels_keys_and_prioritizes_exact_matches() {
        let plugin = settings();
        let list = |q| plugin.search(q, 100, &|| false).unwrap();
        let opacity = &list("opacity")[0];
        for q in ["Background Opacity", "background op", "theme.opacity"] {
            let rows = list(q);
            assert_eq!(rows.first().map(|r| &r.title), Some(&opacity.title), "{q}");
            assert_eq!(rows[0].actions, opacity.actions);
        }
        for row in list("appearance") {
            let key = &row.payload["setting"];
            for q in [&row.title, key] {
                let rows = plugin.search(q, 100, &|| false).unwrap();
                assert_eq!(rows.first().and_then(|r| r.payload.get("setting")), Some(key), "{q}");
            }
        }
        assert_eq!(plugin.search("background", 1, &|| false).unwrap()[0].title, "Background");
        assert_eq!(list("opacity 87")[0].actions[0].id.0, "opacity:87");
        let preview = &list("background #14161c")[0];
        assert_eq!(preview.actions[0].id.0, "background:#14161C");
        assert_eq!(preview.payload["preview"], "#14161C");
    }

    #[test]
    fn appearance_search_guides_only_incomplete_edits() {
        let plugin = settings();
        let search = |q| plugin.search_list(q, None, 100, &|| false).unwrap();
        for q in ["background #", "Background #141", "accent 12"] {
            let result = search(q);
            assert!(result.rows.is_empty());
            assert!(result.empty_state.is_some_and(|s| s.description.contains("six hex")), "{q}");
        }
        for q in ["opacity 101", "background opacity 3"] {
            assert!(search(q).empty_state.is_some_and(|s| s.description.contains("40")), "{q}");
        }
        for q in ["background opacity", "background unknown", "background #14161c", "opacity 87"] {
            assert!(search(q).empty_state.is_none(), "{q}");
        }
    }

    #[test]
    fn appearance_search_offers_only_valid_edits() {
        let plugin = settings();
        let list = |q| plugin.search(q, 100, &|| false).unwrap();
        assert_eq!(list("tokyo night")[0].actions[0].id.0, "preset:tokyo-night");
        assert_eq!(list("accent")[0].actions[0].id.0, "edit-color:accent");
        assert_eq!(list("accent #12abcd")[0].actions[0].id.0, "accent:#12ABCD");
        assert_eq!(list("opacity 87%")[0].actions[0].id.0, "opacity:87");
        for q in ["accent #12", "accent #gg1234", "opacity 101", "opacity 0"] {
            assert!(list(q).is_empty(), "{q}");
        }
    }

    #[test]
    fn invalid_actions_cannot_write_arbitrary_keys_or_values() {
        let plugin = settings();
        let key = StableCommandKey::new(ID, "search");
        for (setting, value) in [
            ("general.hotkey", "true"),
            ("general.dismiss-on-blur", "yes"),
            ("search.max-results", "4"),
            ("search.max-results", "201"),
            ("search.default-currency", "ZZZ"),
            ("clipboard.default-action", "delete"),
        ] {
            let payload = BTreeMap::from([("setting".into(), setting.into())]);
            assert!(matches!(
                plugin.execute(&key, &format!("set:{value}"), &payload, None),
                PluginActionOutcome::Error(_)
            ));
        }
    }

    #[test]
    fn edits_effective_layer_and_keeps_comments_and_other_profiles() {
        let src = "# base\n[search]\nmax-results = 50\n[os.linux.search]\n# local\nmax-results  =  20 # keep\n";
        let mut doc = src.parse::<DocumentMut>().unwrap();
        let setting = Setting {
            path: "search.max-results",
            title: "Max Results",
            kind: Kind::MaxResults(20),
        };
        setting
            .write(&mut doc, "linux", setting.value("37").unwrap())
            .unwrap();
        let edited = doc.to_string();
        assert_eq!(edited, src.replace("20 #", "37 #"));
        for (profile, expected) in [(OsProfile::LinuxX11, 37), (OsProfile::Windows, 50)] {
            assert_eq!(
                AeroCastConfig::parse_for_profile(&edited, profile)
                    .unwrap()
                    .search
                    .max_results,
                expected
            );
        }
    }

    #[test]
    fn creates_missing_sections_and_edits_inline_tables_without_replacing_siblings() {
        let mut doc = "general = { theme = 'dark', dismiss-on-blur = true }\n"
            .parse::<DocumentMut>()
            .unwrap();
        let toggle = Setting {
            path: "general.dismiss-on-blur",
            title: "Dismiss on Blur",
            kind: Kind::Toggle(true),
        };
        let row = toggle.row("blur").unwrap();
        let raw = row.actions[0].id.0.strip_prefix("set:").unwrap();
        toggle
            .write(&mut doc, "linux", toggle.value(raw).unwrap())
            .unwrap();
        let currency = Setting {
            path: "search.default-currency",
            title: "Default Currency",
            kind: Kind::Currency("USD".into()),
        };
        currency
            .write(&mut doc, "linux", currency.value("eur").unwrap())
            .unwrap();
        let config =
            AeroCastConfig::parse_for_profile(&doc.to_string(), OsProfile::LinuxX11).unwrap();
        assert!(!config.general.dismiss_on_blur);
        assert_eq!(config.general.theme, "dark");
        assert_eq!(config.search.default_currency, "EUR");
    }
}
