//! Offline CLDR 47 catalog. See data/UNICODE-LICENSE.txt and docs/emoji.md.
use super::*;

const ID: &str = "builtin.emoji";
const DATA: &str = include_str!("../data/emoji.tsv");
const COMMAND: &str = "⌘\tcommand key\tcmd\tmac\tapple\tmod";

pub struct EmojiPlugin {
    columns: u8,
    tone: Option<char>,
    paste: bool,
    keywords: BTreeMap<String, Vec<String>>,
}

// Preserve the public default picker used by standalone catalog clients.
#[allow(non_upper_case_globals)]
pub const EmojiPlugin: EmojiPlugin = EmojiPlugin {
    columns: 6,
    tone: None,
    paste: false,
    keywords: BTreeMap::new(),
};

fn glyphs() -> &'static std::collections::HashSet<&'static str> {
    static GLYPHS: std::sync::OnceLock<std::collections::HashSet<&str>> =
        std::sync::OnceLock::new();
    GLYPHS.get_or_init(|| {
        rows()
            .filter_map(|r| r.split_once('\t').map(|p| p.0))
            .collect()
    })
}

pub(super) fn custom_keywords(raw: &str) -> Option<BTreeMap<String, Vec<String>>> {
    let mut keywords = BTreeMap::<String, Vec<String>>::new();
    if raw.is_empty() {
        return Some(keywords);
    }
    if raw.len() > 2048 || raw.chars().any(char::is_control) || raw.split(';').count() > 64 {
        return None;
    }
    for pair in raw.split(';') {
        let (glyph, values) = pair.split_once('=')?;
        let glyph = glyph.trim();
        if !glyphs().contains(glyph) {
            return None;
        }
        let aliases = keywords.entry(glyph.to_owned()).or_default();
        for value in values.split(',').map(str::trim) {
            if value.is_empty() || value.len() > 64 || value.contains('=') || aliases.len() >= 16 {
                return None;
            }
            aliases.push(value.to_lowercase());
        }
    }
    Some(keywords)
}

impl EmojiPlugin {
    pub(super) fn new(config: &AeroCastConfig) -> Self {
        use settings::media::pref;
        Self {
            columns: pref(config, ID, "grid-columns")
                .parse()
                .ok()
                .filter(|n| (2..=8).contains(n))
                .unwrap_or(6),
            tone: match pref(config, ID, "skin-tone") {
                "light" => Some('🏻'),
                "medium-light" => Some('🏼'),
                "medium" => Some('🏽'),
                "medium-dark" => Some('🏾'),
                "dark" => Some('🏿'),
                _ => None,
            },
            paste: pref(config, ID, "default-action") == "paste",
            keywords: custom_keywords(pref(config, ID, "custom-keywords")).unwrap_or_default(),
        }
    }

    fn output<'a>(&self, glyph: &'a str) -> &'a str {
        let Some(tone) = self.tone else {
            return glyph;
        };
        if glyph.chars().any(|c| ('🏻'..='🏿').contains(&c)) {
            return glyph;
        }
        let mut chars = glyph.chars();
        let Some(first) = chars.next() else {
            return glyph;
        };
        let tail = chars.as_str().trim_start_matches('\u{fe0f}');
        glyphs()
            .get(format!("{first}{tone}{tail}").as_str())
            .copied()
            .unwrap_or(glyph)
    }

    fn configure(&self, mut row: CatalogEntry) -> CatalogEntry {
        let base = &row.payload["glyph"];
        if let Some(keywords) = self.keywords.get(base) {
            row.keywords.extend(keywords.iter().cloned());
        }
        let output = self.output(base);
        if output != base {
            row.icon = IconSpec::Emoji(output.into());
            if let Some(name) = row.title.strip_suffix(base) {
                row.title = format!("{name}{output}");
            }
        }
        row.actions.push(action(
            "paste",
            if row.category == "Emoji" {
                "Paste Emoji"
            } else {
                "Paste Symbol"
            },
        ));
        if self.paste {
            row.actions.swap(0, 1);
        }
        row.actions[1].shortcut = Some("Mod+Enter".into());
        row.actions.extend([
            result_action("copy-name", "Copy Name"),
            result_action("copy-unicode", "Copy Unicode Code Points"),
            result_action("copy-html", "Copy HTML Entities"),
        ]);
        row
    }
}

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

/// Returns `true` for Unicode emoji (UTS #51 sequences and `Emoji_Presentation`
/// code points) and `false` for plain text Unicode symbols such as punctuation,
/// currency, math operators, arrows, and `⌘`.
fn is_emoji(glyph: &str) -> bool {
    let mut chars = glyph.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if chars.next().is_some() {
        // Every multi-scalar sequence in the bundled CLDR/UTS #51 dataset is an
        // emoji sequence (VS16 emoji, keycap, flag, skin-tone, tag, or ZWJ).
        return true;
    }
    let cp = first as u32;
    cp >= 0x1F000
        || matches!(
            cp,
            0x231A..=0x231B
                | 0x23E9..=0x23EC
                | 0x23F0
                | 0x23F3
                | 0x25FD..=0x25FE
                | 0x2614..=0x2615
                | 0x2648..=0x2653
                | 0x267F
                | 0x2693
                | 0x26A1
                | 0x26AA..=0x26AB
                | 0x26BD..=0x26BE
                | 0x26C4..=0x26C5
                | 0x26CE
                | 0x26D4
                | 0x26EA
                | 0x26F2..=0x26F3
                | 0x26F5
                | 0x26FA
                | 0x26FD
                | 0x2705
                | 0x270A..=0x270B
                | 0x2728
                | 0x274C
                | 0x274E
                | 0x2753..=0x2755
                | 0x2757
                | 0x2795..=0x2797
                | 0x27B0
                | 0x27BF
                | 0x2B1B..=0x2B1C
                | 0x2B50
                | 0x2B55
        )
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
    let (subtitle, category, action_title) = if is_emoji(glyph) {
        (None, "Emoji", "Copy Emoji")
    } else {
        (Some(sequence), "Symbol", "Copy Symbol")
    };
    CatalogEntry {
        stable_key: StableCommandKey::new(ID, &id),
        plugin_id: PluginId::new(ID),
        title: format!("{name}  {glyph}"),
        subtitle,
        keywords,
        icon: IconSpec::Emoji(glyph.into()),
        category: category.into(),
        priority: -5,
        actions: vec![action("copy", action_title)],
        payload: [
            ("glyph".into(), glyph.into()),
            ("picker_exact".into(), literals),
        ]
        .into(),
    }
}

fn grid_entry(row: &str) -> CatalogEntry {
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
    let (subtitle, category, action_title) = if is_emoji(glyph) {
        (None, "Emoji", "Copy Emoji")
    } else {
        (Some(codes.join(" ")), "Symbol", "Copy Symbol")
    };
    CatalogEntry {
        stable_key: StableCommandKey::new(ID, &id),
        plugin_id: PluginId::new(ID),
        title: name.into(),
        subtitle,
        keywords,
        icon: IconSpec::Emoji(glyph.into()),
        category: category.into(),
        priority: 0,
        actions: vec![action("copy", action_title)],
        payload: [("glyph".into(), glyph.into())].into(),
    }
}

fn score_grid_row(
    row: &str,
    q_lower: &str,
    terms: &[&str],
    keywords: &BTreeMap<String, Vec<String>>,
) -> Option<u32> {
    let mut fields = row.split('\t');
    let glyph = fields.next()?;
    let name = fields.next()?;
    if glyph == q_lower || (glyph.contains('\u{fe0f}') && glyph.replace('\u{fe0f}', "") == q_lower)
    {
        return Some(1000);
    }
    let (_, aliases) = identity(glyph);
    let annotations: Vec<&str> = fields
        .chain(aliases.iter().copied())
        .chain(
            keywords
                .get(glyph)
                .into_iter()
                .flatten()
                .map(String::as_str),
        )
        .collect();
    let codes: Vec<String> = glyph
        .chars()
        .map(|c| format!("u+{:04x}", c as u32))
        .collect();
    let full_code = codes.join(" ");
    if full_code == q_lower
        || (glyph.contains('\u{fe0f}') && full_code.replace(" u+fe0f", "") == q_lower)
    {
        return Some(900);
    }
    let name_lower = name.to_lowercase();
    if name_lower == q_lower {
        return Some(500);
    }
    let mut total = 0u32;
    for &term in terms {
        if name_lower == term {
            total += 10;
        } else if annotations.iter().any(|a| a.eq_ignore_ascii_case(term))
            || codes.iter().any(|c| c == term)
            || glyph == term
        {
            total += 4;
        } else if name_lower.contains(term)
            || annotations.iter().any(|a| a.to_lowercase().contains(term))
        {
            total += 1;
        } else {
            return None;
        }
    }
    Some(total)
}

impl BuiltinPlugin for EmojiPlugin {
    fn manifest(&self) -> PluginManifest {
        let mut manifest = builtin_manifest(
            ID,
            "Emoji & Symbols",
            "Offline emoji and Unicode symbol picker",
            vec![
                CommandContribution {
                    id: "picker".into(),
                    title: "Emoji & Unicode Symbols".into(),
                    subtitle: Some("Search by name, keyword or U+ code".into()),
                    mode: CommandMode::RootItemProvider,
                    keywords: vec![
                        "emoji".into(),
                        "symbol".into(),
                        "unicode".into(),
                        "picker".into(),
                        "grid".into(),
                    ],
                    prefix: Some("emoji".into()),
                    interval_secs: None,
                    arguments: Vec::new(),
                    preferences: Vec::new(),
                },
                CommandContribution {
                    id: "grid".into(),
                    title: "Browse Emoji Grid".into(),
                    subtitle: Some("Browse emojis and symbols in a 2D grid".into()),
                    mode: CommandMode::View,
                    keywords: vec![
                        "emoji".into(),
                        "grid".into(),
                        "browse".into(),
                        "symbol".into(),
                        "unicode".into(),
                    ],
                    prefix: None,
                    interval_secs: None,
                    arguments: Vec::new(),
                    preferences: Vec::new(),
                },
            ],
        );
        manifest.capabilities.clipboard_write = true;
        manifest.preferences = settings::media::specs(ID);
        manifest
    }

    fn search_on_empty(&self) -> bool {
        true
    }

    fn search(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        if cancelled() || limit == 0 || query.len() > 1024 || query.chars().any(char::is_control) {
            return Ok(Vec::new());
        }
        let trimmed = query.trim();
        if trimmed.is_empty() {
            let mut out = Vec::with_capacity(limit.min(256));
            for row in rows().take(limit) {
                if cancelled() {
                    return Ok(Vec::new());
                }
                out.push(self.configure(grid_entry(row)));
            }
            return Ok(out);
        }
        let q_lower = trimmed.to_lowercase();
        let terms: Vec<&str> = q_lower.split_whitespace().collect();
        if terms.is_empty() || terms.len() > 32 {
            return Ok(Vec::new());
        }
        let mut hits: Vec<(u32, usize, &'static str)> = Vec::new();
        for (idx, row) in rows().enumerate() {
            if idx & 127 == 0 && cancelled() {
                return Ok(Vec::new());
            }
            if let Some(score) = score_grid_row(row, &q_lower, &terms, &self.keywords) {
                hits.push((score, idx, row));
            }
        }
        if cancelled() {
            return Ok(Vec::new());
        }
        hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        Ok(hits
            .into_iter()
            .take(limit)
            .map(|(_, _, row)| self.configure(grid_entry(row)))
            .collect())
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        let command = self.manifest().commands.remove(0);
        let picker = CatalogEntry {
            stable_key: StableCommandKey::new(ID, &command.id),
            plugin_id: PluginId::new(ID),
            title: command.title,
            subtitle: command.subtitle,
            keywords: command.keywords,
            icon: IconSpec::Symbol("smile".into()),
            category: "Picker".into(),
            priority: 0,
            actions: vec![
                action("open", "Open Picker"),
                ActionNode {
                    id: ActionId("grid".into()),
                    title: "Browse Emoji Grid".into(),
                    shortcut: Some("Mod+Enter".into()),
                    destructive: false,
                    section: None,
                },
            ],
            payload: BTreeMap::new(),
        };
        std::iter::once(picker)
            .chain(rows().map(|r| self.configure(entry(r))))
            .collect()
    }

    fn execute(
        &self,
        key: &StableCommandKey,
        action_id: &str,
        payload: &BTreeMap<String, String>,
        _fallback_text: Option<&str>,
    ) -> PluginActionOutcome {
        if key.plugin_id() == Some(ID)
            && ((key.command_id() == Some("grid") && matches!(action_id, "open" | "grid" | "run"))
                || (key.command_id() == Some("picker") && action_id == "grid"))
        {
            return PluginActionOutcome::PushGrid {
                placeholder: "Search emojis…".into(),
                columns: self.columns,
            };
        }
        // Resolve the canonical sequence from the bundle, not user-supplied text.
        let glyph = payload.get("glyph").and_then(|value| {
            rows()
                .filter_map(|row| row.split_once('\t'))
                .find(|(g, _)| *g == value)
        });
        match glyph {
            Some((g, fields)) if *key == StableCommandKey::new(ID, &identity(g).0) =>
            {
                let g = self.output(g);
                if action_id == "paste" {
                    return PluginActionOutcome::PasteToOrigin {
                        text: g.into(),
                        hud: None,
                        hide_overlay: true,
                    };
                }
                let text = match action_id {
                    "copy" => g.to_owned(),
                    "copy-name" => fields.split('\t').next().unwrap_or_default().to_owned(),
                    "copy-unicode" => g.chars().map(|c| format!("U+{:04X}", c as u32))
                        .collect::<Vec<_>>().join(" "),
                    "copy-html" => g.chars().map(|c| format!("&#x{:X};", c as u32)).collect(),
                    _ => return PluginActionOutcome::Error("Invalid symbol action".into()),
                };
                PluginActionOutcome::CopyToClipboard {
                    text,
                    concealed: false,
                    hud: Some(format!("Copied {g}")),
                    hide_overlay: true,
                }
            }
            _ => PluginActionOutcome::Error("Invalid symbol or action".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_keywords_match_catalog_and_grid_without_changing_glyph_identity() {
        let mut config = AeroCastConfig::default_for_profile(cast_platform::OsProfile::Macos);
        config
            .plugin_overrides
            .entry(ID.into())
            .or_default()
            .preferences
            .insert(
                "custom-keywords".into(),
                "🚀=LaunchDay,redeploy;✅=shipcheck".into(),
            );
        let plugin = EmojiPlugin::new(&config);
        let rocket = plugin
            .root_items()
            .into_iter()
            .find(|r| r.stable_key.command_id() == Some("rocket"))
            .unwrap();
        assert!(rocket.keywords.iter().any(|kw| kw == "launchday"));
        let result = plugin.search("REDEPLOY rocket", 5, &|| false).unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].stable_key, rocket.stable_key);
        assert_eq!(
            plugin.search("shipcheck", 1, &|| false).unwrap()[0].payload["glyph"],
            "✅"
        );
        for invalid in ["unlisted=tag", "🚀=", "🚀=one,,two", "🚀=one\ntwo"] {
            assert!(custom_keywords(invalid).is_none());
        }
    }

    #[test]
    fn preferences_apply_to_base_glyphs_and_preserve_explicit_tones() {
        let mut config = AeroCastConfig::default_for_profile(cast_platform::OsProfile::Macos);
        config
            .plugin_overrides
            .entry(ID.into())
            .or_default()
            .preferences = BTreeMap::from([
            ("skin-tone".into(), "medium".into()),
            ("default-action".into(), "paste".into()),
            ("grid-columns".into(), "4".into()),
        ]);
        let plugin = EmojiPlugin::new(&config);
        assert_eq!(plugin.output("👩‍💻"), "👩🏽‍💻");
        assert_eq!(plugin.output("👩🏻‍💻"), "👩🏻‍💻");
        assert_eq!(plugin.output("🚀"), "🚀");
        let row = plugin
            .search("👍", 10, &|| false)
            .unwrap()
            .into_iter()
            .find(|r| r.payload["glyph"] == "👍")
            .unwrap();
        assert_eq!(row.actions[0].id.0, "paste");
        assert_eq!(row.actions[1].id.0, "copy");
        for (action, expected) in [
            ("copy-unicode", "U+1F44D U+1F3FD"),
            ("copy-html", "&#x1F44D;&#x1F3FD;"),
        ] {
            assert!(matches!(
                plugin.execute(&row.stable_key, action, &row.payload, None),
                PluginActionOutcome::CopyToClipboard { text, .. } if text == expected
            ));
        }
        assert!(
            matches!(plugin.execute(&row.stable_key, "paste", &row.payload, None), PluginActionOutcome::PasteToOrigin { text, .. } if text == "👍🏽")
        );
        assert!(matches!(
            plugin.execute(
                &StableCommandKey::new(ID, "grid"),
                "open",
                &BTreeMap::new(),
                None
            ),
            PluginActionOutcome::PushGrid { columns: 4, .. }
        ));
    }

    #[test]
    fn grid_command_opens_six_column_grid() {
        let manifest = EmojiPlugin.manifest();
        assert!(manifest.commands.iter().any(|c| c.id == "grid"));
        assert!(EmojiPlugin.search_on_empty());

        let expected = PluginActionOutcome::PushGrid {
            placeholder: "Search emojis…".into(),
            columns: 6,
        };
        assert_eq!(
            EmojiPlugin.execute(
                &StableCommandKey::new(ID, "grid"),
                "open",
                &BTreeMap::new(),
                None,
            ),
            expected
        );
        assert_eq!(
            EmojiPlugin.execute(
                &StableCommandKey::new(ID, "picker"),
                "grid",
                &BTreeMap::new(),
                None,
            ),
            expected
        );
    }

    #[test]
    fn grid_search_and_copy_action_work_and_respect_cancellation() {
        let initial = EmojiPlugin.search("", 24, &|| false).unwrap();
        assert_eq!(initial.len(), 24);
        assert!(initial.iter().all(|e| {
            let IconSpec::Emoji(g) = &e.icon else {
                return false;
            };
            let emoji = is_emoji(g);
            e.actions[0].id.0 == "copy"
                && e.actions[0].title == if emoji { "Copy Emoji" } else { "Copy Symbol" }
                && e.category == if emoji { "Emoji" } else { "Symbol" }
                && e.subtitle.is_none() == emoji
        }));
        assert!(EmojiPlugin.search("", 24, &|| true).unwrap().is_empty());

        let hits = EmojiPlugin.search("rocket", 10, &|| false).unwrap();
        let rocket = hits
            .iter()
            .find(|e| e.stable_key == StableCommandKey::new(ID, "rocket"))
            .expect("rocket emoji should appear in grid search");
        assert_eq!(hits[0].icon, IconSpec::Emoji("🚀".into()));
        assert_eq!(rocket.icon, IconSpec::Emoji("🚀".into()));
        assert_eq!(rocket.category, "Emoji");
        assert_eq!(rocket.subtitle, None);
        assert_eq!(rocket.actions[0].title, "Copy Emoji");
        assert_eq!(
            EmojiPlugin.execute(&rocket.stable_key, "copy", &rocket.payload, None),
            PluginActionOutcome::CopyToClipboard {
                text: "🚀".into(),
                concealed: false,
                hud: Some("Copied 🚀".into()),
                hide_overlay: true,
            }
        );

        let by_code = EmojiPlugin.search("U+1F680", 5, &|| false).unwrap();
        assert_eq!(by_code[0].icon, IconSpec::Emoji("🚀".into()));

        let by_annotation = EmojiPlugin.search("cancer", 10, &|| false).unwrap();
        assert!(
            by_annotation
                .iter()
                .any(|e| e.icon == IconSpec::Emoji("🦀".into()))
        );
    }
}
