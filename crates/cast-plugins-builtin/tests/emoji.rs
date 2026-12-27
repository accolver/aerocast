use cast_config::AeroCastConfig;
use cast_core::{CoreEffect, FrecencyRecord, LauncherState};
use cast_platform::{BackendCapabilities, OsProfile, SimInstant, SimWallTime};
use cast_plugin_api::{BuiltinPlugin, CatalogEntry, PluginActionOutcome, PluginId};
use cast_plugins_builtin::EmojiPlugin;
use cast_protocol::{ActionId, IconSpec, ListItem, StableCommandKey, UiIntent, ViewNode};
use std::collections::{HashMap, HashSet};

fn glyph(e: &CatalogEntry) -> &str {
    &e.payload["glyph"]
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
fn legacy_keys_survive_and_copy_rejects_bad_actions_and_forged_payloads() {
    let entries = EmojiPlugin.root_items();
    for (id, g) in [
        ("rocket", "🚀"),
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
            (key.clone(), "copy", [("glyph".into(), "🔥".into())].into()),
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
    let mut s = LauncherState::new(config, BackendCapabilities::all());
    s.configure_plugins([EmojiPlugin.manifest()], &HashMap::new())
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
