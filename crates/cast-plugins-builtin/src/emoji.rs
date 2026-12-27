//! Offline CLDR 47 catalog. See data/UNICODE-LICENSE.txt and docs/emoji.md.
use super::*;

const ID: &str = "builtin.emoji";
const DATA: &str = include_str!("../data/emoji.tsv");
const COMMAND: &str = "⌘\tcommand key\tcmd\tmac\tapple\tmod";

pub struct EmojiPlugin;

fn rows() -> impl Iterator<Item = &'static str> {
    DATA.lines().chain([COMMAND])
}

// Preserve existing aliases and stored frecency across the dataset upgrade.
fn identity(glyph: &str) -> (String, &'static [&'static str]) {
    let (id, aliases): (&str, &[&str]) = match glyph {
        "🚀" => ("rocket", &["ship", "fast"]),
        "✨" => ("sparkles", &["new", "clean"]),
        "🔥" => ("fire", &[]),
        "✅" => ("check", &["pass", "ok"]),
        "⚠️" => ("warning", &["alert"]),
        "🔒" => ("lock", &["security", "crypto", "safe"]),
        "→" => ("arrow-right", &["next", "right arrow"]),
        "⌘" => ("cmd", &[]),
        _ => {
            let scalars = glyph
                .chars()
                .map(|c| format!("{:x}", c as u32))
                .collect::<Vec<_>>();
            return (format!("u-{}", scalars.join("-")), &[]);
        }
    };
    (id.into(), aliases)
}

fn action(id: &str, title: &str) -> ActionNode {
    ActionNode {
        id: ActionId(id.into()),
        title: title.into(),
        shortcut: Some("Enter".into()),
        destructive: false,
        section: None,
    }
}

fn entry(row: &str) -> CatalogEntry {
    let mut fields = row.split('\t');
    let glyph = fields.next().unwrap();
    let name = fields.next().expect("generated CLDR row has a short name");
    let (id, aliases) = identity(glyph);
    let codes = glyph
        .chars()
        .map(|c| format!("U+{:04X}", c as u32))
        .collect::<Vec<_>>();
    let mut keywords: Vec<_> = fields
        .chain(aliases.iter().copied())
        .map(String::from)
        .collect();
    keywords.push(glyph.into());
    keywords.push(name.to_lowercase());
    keywords.extend(codes.iter().map(|c| c.to_ascii_lowercase()));
    // CLDR omits VS16. Accept either spelling but always copy the qualified
    // sequence. Component codes stay ordinary keywords in longer sequences.
    let sequence = codes.join(" ");
    let mut literals = format!("{glyph}\n{sequence}");
    if glyph.contains('\u{fe0f}') {
        let plain = glyph.replace('\u{fe0f}', "");
        let plain_codes = sequence.replace(" U+FE0F", "");
        literals.push_str(&format!("\n{plain}\n{plain_codes}"));
    }
    CatalogEntry {
        stable_key: StableCommandKey::new(ID, &id),
        plugin_id: PluginId::new(ID),
        title: format!("{name}  {glyph}"),
        subtitle: Some(sequence),
        keywords,
        icon: IconSpec::Emoji(glyph.into()),
        category: "Symbol".into(),
        priority: -5,
        actions: vec![action("copy", "Copy Symbol")],
        payload: [
            ("glyph".into(), glyph.into()),
            ("picker_exact".into(), literals),
        ]
        .into(),
    }
}

impl BuiltinPlugin for EmojiPlugin {
    fn manifest(&self) -> PluginManifest {
        let mut manifest = builtin_manifest(
            ID,
            "Emoji & Symbols",
            "Offline emoji and Unicode symbol picker",
            vec![CommandContribution {
                id: "picker".into(),
                title: "Emoji & Unicode Symbols".into(),
                subtitle: Some("Search by name, keyword or U+ code".into()),
                mode: CommandMode::RootItemProvider,
                keywords: vec![
                    "emoji".into(),
                    "symbol".into(),
                    "unicode".into(),
                    "picker".into(),
                ],
                prefix: Some("emoji".into()),
                interval_secs: None,
                arguments: Vec::new(),
                preferences: Vec::new(),
            }],
        );
        manifest.capabilities.clipboard_write = true;
        manifest
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        let command = self.manifest().commands.remove(0);
        let picker = CatalogEntry {
            stable_key: StableCommandKey::new(ID, &command.id),
            plugin_id: PluginId::new(ID),
            title: command.title,
            subtitle: command.subtitle,
            keywords: command.keywords,
            icon: IconSpec::Emoji("😀".into()),
            category: "Picker".into(),
            priority: 0,
            actions: vec![action("open", "Open Picker")],
            payload: BTreeMap::new(),
        };
        std::iter::once(picker).chain(rows().map(entry)).collect()
    }

    fn execute(
        &self,
        key: &StableCommandKey,
        action_id: &str,
        payload: &BTreeMap<String, String>,
        _fallback_text: Option<&str>,
    ) -> PluginActionOutcome {
        // Resolve the canonical sequence from the bundle, not user-supplied text.
        let glyph = payload.get("glyph").and_then(|value| {
            rows()
                .filter_map(|row| row.split_once('\t'))
                .map(|(g, _)| g)
                .find(|g| g == value)
        });
        match glyph {
            Some(g) if action_id == "copy" && *key == StableCommandKey::new(ID, &identity(g).0) => {
                PluginActionOutcome::CopyToClipboard {
                    text: g.into(),
                    concealed: false,
                    hud: Some(format!("Copied {g}")),
                    hide_overlay: true,
                }
            }
            _ => PluginActionOutcome::Error("Invalid symbol or action".into()),
        }
    }
}
