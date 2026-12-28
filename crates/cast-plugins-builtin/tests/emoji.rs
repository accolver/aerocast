use cast_config::AeroCastConfig;
use cast_core::{CoreEffect, FrecencyRecord, LauncherState};
use cast_platform::{BackendCapabilities, OsProfile, SimInstant, SimWallTime};
use cast_plugin_api::{BuiltinPlugin, CatalogEntry, PluginActionOutcome, PluginId};
use cast_plugins_builtin::{CalcPlugin, EmojiPlugin};
use cast_protocol::{ActionId, IconSpec, ListItem, StableCommandKey, UiIntent, ViewNode};
use std::collections::{HashMap, HashSet};

fn glyph(e: &CatalogEntry) -> &str {
    &e.payload["glyph"]
}

#[test]
fn standalone_codes_beat_frequently_used_sequences_in_both_modes() {
    let mut s = launcher(Default::default());
    for (code, glyph, component) in [("U+1F469", "👩", "👩🏽‍💻"), ("U+2764", "❤️", "❤️‍🔥")]
    {
        let popular = search(&mut s, &format!("emoji {component}")).remove(0);
        activate(&mut s, &popular, "copy");
        for prefix in ["", "emoji "] {
            let q = format!("{prefix}{code}");
            assert_eq!(
                search(&mut s, &q)[0].icon,
                IconSpec::Emoji(glyph.into()),
                "{q}"
            );
        }
    }
}

#[test]
fn literal_glyphs_beat_annotation_matches_and_accept_missing_vs16() {
    let mut s = launcher(Default::default());
    for (query, glyph) in [
        ("+", "+"),
        ("!", "!"),
        ("❤", "❤️"),
        ("❤️", "❤️"),
        ("🏳‍🌈", "🏳️‍🌈"),
    ] {
        for prefix in ["emoji ", ""] {
            let q = format!("{prefix}{query}");
            assert_eq!(
                search(&mut s, &q).first().map(|i| &i.icon),
                Some(&IconSpec::Emoji(glyph.into())),
                "{q}"
            );
        }
    }
}

#[test]
fn picker_index_replacement_drops_stale_keys_and_deduplicates_aliases() {
    let mut cfg = AeroCastConfig::default_for_profile(OsProfile::Macos);
    cfg.aliases
        .insert("builtin.emoji:rocket".into(), "launch".into());
    let mut s = configured_launcher(cfg, Default::default());
    assert_eq!(
        search(&mut s, "launch")
            .iter()
            .filter(|item| item.stable_key.command_id() == Some("rocket"))
            .count(),
        1
    );
    let id = PluginId::new("builtin.emoji");
    let mut entries = EmojiPlugin.root_items();
    entries.retain(|entry| matches!(entry.stable_key.command_id(), Some("picker" | "rocket")));
    s.set_plugin_entries(&id, entries, SimWallTime(12)).unwrap();
    assert!(search(&mut s, "🦀").is_empty());
    assert_eq!(search(&mut s, "launch").len(), 1);
    s.set_plugin_entries(&id, Vec::new(), SimWallTime(13))
        .unwrap();
    assert!(search(&mut s, "launch").is_empty());
    assert!(search(&mut s, "emoji ").is_empty());
    s.install_catalog(
        launcher(Default::default()),
        SimInstant(14),
        SimWallTime(14),
    );
    assert_eq!(search(&mut s, "🦀").len(), 1);
}

#[test]
fn bundled_data_covers_sequences_symbols_and_non_title_annotations() {
    let entries = EmojiPlugin.root_items();
    let mut seen = HashSet::new();
    let mut keys = HashSet::new();
    for e in &entries {
        assert!(keys.insert(&e.stable_key));
        if e.stable_key.command_id() == Some("picker") {
            continue;
        }
        let g = glyph(e);
        assert!(seen.insert(g) && !g.is_empty() && !g.chars().any(char::is_control));
        assert!(matches!(&e.icon, IconSpec::Emoji(s) if s == g));
        assert!(e.title.contains(g));
        assert_eq!(e.actions[0].id.0, "copy");
    }
    assert!(seen.len() > 3800, "only {} entries", seen.len());
    for g in ["👩🏽‍💻", "🏳️‍🌈", "🇳🇿", "1️⃣", "∞", "≠", "→", "⌘", "€", "⚠️"]
    {
        assert!(seen.contains(g), "missing {g}");
    }
    let crab = entries
        .iter()
        .find(|e| e.payload.get("glyph").is_some_and(|g| g == "🦀"))
        .unwrap();
    assert!(crab.keywords.iter().any(|k| k == "cancer"));
}

#[test]
fn emojis_use_emoji_category_without_unicode_subtitle_while_symbols_keep_both() {
    let mut s = launcher(HashMap::new());
    for (query, glyph) in [
        ("flag in hole", "⛳"),
        ("flag: Afghanistan", "🇦🇫"),
        ("rocket", "🚀"),
        ("emoji 👩🏽‍💻", "👩🏽‍💻"),
        ("emoji 1️⃣", "1️⃣"),
        ("emoji ❤️", "❤️"),
    ] {
        let hits = search(&mut s, query);
        let item = hits
            .iter()
            .find(|it| it.icon == IconSpec::Emoji(glyph.into()))
            .unwrap_or_else(|| panic!("{query} missed {glyph}"));
        assert_eq!(item.subtitle, None, "{glyph} should omit codepoint subtitle");
        assert_eq!(
            item.accessories.first().map(|a| a.text.as_str()),
            Some("Emoji"),
            "{glyph} should show Emoji accessory"
        );
        assert_eq!(item.actions[0].title, "Copy Emoji");
    }

    // Searching by Unicode codepoint still finds emojis even though the subtitle is hidden.
    let by_code = search(&mut s, "U+26F3");
    let flag_in_hole = by_code
        .iter()
        .find(|it| it.icon == IconSpec::Emoji("⛳".into()))
        .expect("U+26F3 should still match ⛳");
    assert_eq!(flag_in_hole.subtitle, None);
    assert_eq!(
        flag_in_hole.accessories.first().map(|a| a.text.as_str()),
        Some("Emoji")
    );

    // Non-emoji Unicode symbols still display their Symbol label and U+ codepoint.
    for (query, glyph, code) in [
        ("emoji U+221E", "∞", "U+221E"),
        ("emoji command key", "⌘", "U+2318"),
        ("emoji right-pointing arrow", "→", "U+2192"),
    ] {
        let hits = search(&mut s, query);
        let item = hits
            .iter()
            .find(|it| it.icon == IconSpec::Emoji(glyph.into()))
            .unwrap_or_else(|| panic!("{query} missed {glyph}"));
        assert_eq!(item.subtitle.as_deref(), Some(code));
        assert_eq!(
            item.accessories.first().map(|a| a.text.as_str()),
            Some("Symbol")
        );
        assert_eq!(item.actions[0].title, "Copy Symbol");
    }
}

#[test]
fn legacy_keys_survive_and_copy_rejects_bad_actions_and_forged_payloads() {
    let entries = EmojiPlugin.root_items();
    for (id, g) in [
        ("rocket", "🚀"),
        ("sparkles", "✨"),
        ("fire", "🔥"),
        ("check", "✅"),
        ("lock", "🔒"),
        ("warning", "⚠️"),
        ("cmd", "⌘"),
        ("arrow-right", "→"),
    ] {
        let key = StableCommandKey::new("builtin.emoji", id);
        let e = entries.iter().find(|e| e.stable_key == key).unwrap();
        assert_eq!(glyph(e), g);
        assert!(
            matches!(EmojiPlugin.execute(&key,"copy",&e.payload, Some("ignore")), PluginActionOutcome::CopyToClipboard {text,concealed:false,hide_overlay:true,..} if text==g)
        );
        for (k, action, payload) in [
            (key.clone(), "copy", Default::default()),
            (key.clone(), "delete", e.payload.clone()),
            (
                StableCommandKey::new("builtin.apps", id),
                "copy",
                e.payload.clone(),
            ),
            (
                StableCommandKey::new("builtin.emoji", "bogus"),
                "copy",
                e.payload.clone(),
            ),
            (
                key.clone(),
                "copy",
                [("glyph".into(), "🚀\u{202e}bad".into())].into(),
            ),
            (key.clone(), "copy", [("glyph".into(), "🌮".into())].into()),
        ] {
            assert!(
                matches!(
                    EmojiPlugin.execute(&k, action, &payload, None),
                    PluginActionOutcome::Error(_)
                ),
                "{k:?} {action} {payload:?}"
            );
        }
    }
}

fn launcher(records: HashMap<StableCommandKey, FrecencyRecord>) -> LauncherState {
    let config = AeroCastConfig::default_for_profile(OsProfile::Macos);
    configured_launcher(config, records)
}

fn configured_launcher(
    config: AeroCastConfig,
    records: HashMap<StableCommandKey, FrecencyRecord>,
) -> LauncherState {
    let mut s = LauncherState::new(config, BackendCapabilities::all());
    s.configure_plugins(
        [EmojiPlugin.manifest(), CalcPlugin("USD".into(), Default::default()).manifest()],
        &HashMap::new(),
    )
    .unwrap();
    s.set_plugin_entries(
        &PluginId::new("builtin.emoji"),
        EmojiPlugin.root_items(),
        SimWallTime(10),
    )
    .unwrap();
    s.load_frecency(records);
    assert!(s.show(None, SimInstant(1), SimWallTime(10)));
    s
}

#[test]
fn custom_prefix_filters_fallbacks_and_obeys_result_limit() {
    let config = AeroCastConfig::parse_for_profile(
        r#"
        [plugins."builtin.emoji"]
        prefix = "glyph"
        [aliases]
        "builtin.emoji:picker" = "pick"
        [search]
        max-results = 5
        fallback-commands = ["builtin.emoji:rocket"]
        "#,
        OsProfile::Macos,
    )
    .unwrap();
    let mut s = configured_launcher(config, Default::default());
    let picker = search(&mut s, "pick").remove(0);
    activate(&mut s, &picker, "open");
    assert_eq!(s.active_root_query().unwrap().1, "glyph ");
    let first = search(&mut s, "GLYPH   ");
    assert_eq!(first.len(), 5);
    assert!(first.iter().all(|row| row.actions[0].id.0 == "copy"));
    assert_eq!(first, search(&mut s, "glyph "));
    assert!(search(&mut s, "glyph nonexistentqwerty").is_empty());
    let ticket = s.active_root_query().unwrap().0;
    let calc = CalcPlugin("USD".into(), Default::default()).inline_query("2+2", SimWallTime(13)).unwrap();
    s.set_inline_results(ticket, [(calc.plugin_id.clone(), Some(calc))]);
    assert!(
        matches!(s.snapshot().active_view, Some(ViewNode::List{sections,..}) if sections.is_empty())
    );
    assert!(search(&mut s, "glyph \u{202e}rocket").is_empty());
    assert_eq!(
        search(&mut s, "glyph 1️⃣")[0].icon,
        IconSpec::Emoji("1️⃣".into())
    );
}

#[test]
fn decay_and_repeated_activation_change_browse_order_without_merging_variants() {
    let old = StableCommandKey::new("builtin.emoji", "rocket");
    let recent = StableCommandKey::new("builtin.emoji", "fire");
    let mut s = launcher(
        [
            (
                old.clone(),
                FrecencyRecord {
                    score: 10.,
                    last_used_epoch_secs: 11 - 7 * 86400 * 4,
                },
            ),
            (
                recent.clone(),
                FrecencyRecord {
                    score: 1.,
                    last_used_epoch_secs: 11,
                },
            ),
        ]
        .into(),
    );
    assert_eq!(search(&mut s, "emoji ")[0].stable_key, recent);
    let item = search(&mut s, "emoji rocket").remove(0);
    assert_eq!(item.stable_key, old);
    activate(&mut s, &item, "copy");
    assert_eq!(search(&mut s, "emoji ")[0].stable_key, old);
    let effects = activate(&mut s, &item, "copy");
    assert!(matches!(effects.first(),Some(CoreEffect::PersistFrecency {score,..}) if *score>2.6));
    assert_ne!(
        search(&mut s, "emoji 👍🏽")[0].stable_key,
        search(&mut s, "emoji 👍🏻")[0].stable_key
    );
}

fn search(s: &mut LauncherState, q: &str) -> Vec<ListItem> {
    let snap = s.snapshot();
    let Some(ViewNode::List { frame_id, .. }) = snap.active_view else {
        panic!()
    };
    s.handle_intent(
        UiIntent::QueryChanged {
            session_id: snap.session_id.unwrap(),
            frame_id,
            query: q.into(),
        },
        SimInstant(2),
        SimWallTime(11),
    );
    let Some(ViewNode::List { sections, .. }) = s.snapshot().active_view else {
        panic!()
    };
    sections.into_iter().flat_map(|sec| sec.items).collect()
}

fn activate(s: &mut LauncherState, item: &ListItem, action: &str) -> Vec<CoreEffect> {
    let snap = s.snapshot();
    let Some(ViewNode::List { frame_id, .. }) = snap.active_view else {
        panic!()
    };
    s.handle_intent(
        UiIntent::Activate {
            session_id: snap.session_id.unwrap(),
            frame_id,
            target_item_id: item.id.clone(),
            action_id: ActionId(action.into()),
        },
        SimInstant(3),
        SimWallTime(12),
    )
}

#[test]
fn picker_opens_in_launcher_and_scoped_search_handles_cldr_codes_and_zwj() {
    let mut s = launcher(HashMap::new());
    assert_eq!(search(&mut s, "").len(), 1, "do not flood an idle launcher");
    let picker = search(&mut s, "emoji").remove(0);
    assert_eq!(picker.stable_key.command_id(), Some("picker"));
    assert!(activate(&mut s, &picker, "open").is_empty());
    assert_eq!(s.active_root_query().unwrap().1, "emoji ");
    for (q, g) in [
        ("emoji CANCER", "🦀"),
        ("emoji U+221E", "∞"),
        ("emoji  technologist   woman   medium skin tone", "👩🏽‍💻"),
        ("emoji 🏳️‍🌈", "🏳️‍🌈"),
        ("emoji flag: New Zealand", "🇳🇿"),
        ("rocket", "🚀"),
        ("emoji command key", "⌘"),
    ] {
        let hits = search(&mut s, q);
        assert!(hits.iter().any(|it| it.title.contains(g)), "{q} missed {g}");
    }
    assert!(search(&mut s, "emoji zzzzzzzzzzzzzzz").is_empty());
    assert!(search(&mut s, "emoji U+D800").is_empty());
    assert!(search(&mut s, &format!("emoji {}", "a ".repeat(5000))).is_empty());
    assert_eq!(
        search(&mut s, "emoji U+1F469")[0].icon,
        IconSpec::Emoji("👩".into())
    );
}

#[test]
fn only_current_copy_records_usage_and_reload_ranks_it_first() {
    let mut s = launcher(HashMap::new());
    let row = search(&mut s, "emoji 👩🏽‍💻").remove(0);
    assert!(activate(&mut s, &row, "forged").is_empty());
    search(&mut s, "emoji infinity");
    assert!(activate(&mut s, &row, "copy").is_empty());
    search(&mut s, "emoji 👩🏽‍💻");
    let effects = activate(&mut s, &row, "copy");
    let [
        CoreEffect::PersistFrecency {
            stable_key,
            score,
            last_used_epoch_secs,
        },
        CoreEffect::ExecutePluginAction {
            action_id, payload, ..
        },
    ] = effects.as_slice()
    else {
        panic!("{effects:?}")
    };
    assert_eq!(stable_key, &row.stable_key);
    assert_eq!((*score, *last_used_epoch_secs), (1., 12));
    assert!(
        matches!(EmojiPlugin.execute(stable_key,&action_id.0,payload,None),PluginActionOutcome::CopyToClipboard {text,..} if text=="👩🏽‍💻")
    );
    assert_eq!(search(&mut s, "emoji ")[0].stable_key, *stable_key);
    let mut reloaded = launcher(
        [(
            stable_key.clone(),
            FrecencyRecord {
                score: *score,
                last_used_epoch_secs: *last_used_epoch_secs,
            },
        )]
        .into(),
    );
    assert_eq!(search(&mut reloaded, "emoji ")[0].stable_key, *stable_key);
    assert!(
        !search(&mut reloaded, "emoji infinity")
            .iter()
            .any(|it| it.stable_key == *stable_key)
    );
}
