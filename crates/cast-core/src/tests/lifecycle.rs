use super::*;

const NOW: SimInstant = SimInstant(100);
const WALL: SimWallTime = SimWallTime(100);

#[test]
fn reload_toast_expires_without_clearing_a_replacement() {
    let mut state = launcher();
    state.show_reload_toast(NOW);
    assert!(!state.expire_toast(NOW.saturating_add_ms(2_999)));
    assert!(state.snapshot().toast.unwrap().transient);
    assert!(state.expire_toast(NOW.saturating_add_ms(3_000)));
    assert!(state.snapshot().toast.is_none());

    state.show_reload_toast(NOW.saturating_add_ms(4_000));
    let first_id = state.snapshot().toast.unwrap().id;
    state.show_reload_toast(NOW.saturating_add_ms(5_000));
    let second_id = state.snapshot().toast.unwrap().id;
    assert_ne!(first_id, second_id, "each toast gets a fresh animation id");
    assert!(!state.expire_toast(NOW.saturating_add_ms(7_000)));
    assert!(state.expire_toast(NOW.saturating_add_ms(8_000)));

    state.show_reload_toast(NOW.saturating_add_ms(9_000));
    state.show_toast(ToastStyle::Failure, "Failed", None);
    // Arms a fresh 3-second deadline on the next tick instead of inheriting the previous one.
    assert!(!state.expire_toast(NOW.saturating_add_ms(12_000)));
    assert!(state.snapshot().toast.unwrap().transient);
    assert_eq!(state.snapshot().toast.unwrap().title, "Failed");
    assert!(!state.expire_toast(NOW.saturating_add_ms(14_999)));
    assert!(state.expire_toast(NOW.saturating_add_ms(15_000)));
    assert!(state.snapshot().toast.is_none());
}

fn launcher() -> LauncherState {
    let mut state = LauncherState::new(
        AeroCastConfig::default_for_profile(OsProfile::Macos),
        BackendCapabilities::all(),
    );
    state
        .configure_plugins(
            [
                test_manifest("builtin.scripts"),
                test_manifest("builtin.calc"),
            ],
            &HashMap::new(),
        )
        .unwrap();
    state.show(None, NOW, WALL);
    state
}

fn entry(path: &str) -> CatalogEntry {
    CatalogEntry {
        plugin_id: PluginId::new("builtin.scripts"),
        stable_key: StableCommandKey::new("builtin.scripts", path),
        title: path.into(),
        subtitle: None,
        keywords: vec![],
        icon: IconSpec::Emoji("S".into()),
        category: "Scripts".into(),
        priority: 0,
        actions: vec![ActionNode {
            id: ActionId("run".into()),
            title: "Run".into(),
            shortcut: None,
            destructive: false,
            section: None,
        }],
        payload: BTreeMap::from([("path".into(), path.into())]),
    }
}

#[test]
fn opted_in_root_contact_uses_the_live_result_instead_of_the_search_command() {
    let mut state = launcher();
    let owner = PluginId::new("builtin.contacts");
    state
        .configure_plugins([test_manifest(owner.as_str())], &HashMap::new())
        .unwrap();
    state.show(None, NOW, WALL);
    let mut contact = entry("Sam");
    contact.plugin_id = owner.clone();
    contact.stable_key = StableCommandKey::new(owner.as_str(), "search");
    contact.payload = BTreeMap::from([("contact".into(), "live-row".into())]);
    let ticket = state.current_ticket().unwrap();
    state.handle_intent(
        UiIntent::QueryChanged {
            session_id: ticket.session,
            frame_id: ticket.frame,
            query: "Sam".into(),
        },
        NOW,
        WALL,
    );
    let ticket = state.current_ticket().unwrap();
    state.set_root_file_results(ticket, vec![contact.clone()]);
    assert!(state.root_file_results.is_empty());
    state.config.search.include_contacts = true;
    assert!(state.set_root_file_results(ticket, vec![contact]));
    let item = &state.root_file_results[0].item;
    let effects = state.handle_intent(
        UiIntent::Activate {
            session_id: ticket.session,
            frame_id: ticket.frame,
            target_item_id: item.id.clone(),
            action_id: item.actions[0].id.clone(),
        },
        NOW,
        WALL,
    );
    assert!(
        matches!(effects.as_slice(), [CoreEffect::ExecutePluginAction { plugin_id, payload, .. }]
        if plugin_id == &owner && payload["contact"] == "live-row")
    );
}

#[test]
fn search_sensitivity_preserves_exact_aliases_and_limits_description_matches() {
    let mut state = launcher();
    let mut demo = entry("Terminal");
    demo.subtitle = Some("Shell prompt".into());
    state
        .config
        .aliases
        .insert(demo.stable_key.0.clone(), "termapp".into());
    state
        .set_plugin_entries(&demo.plugin_id.clone(), vec![demo], WALL)
        .unwrap();
    let mut finds = |level: &str, query: &str| {
        state.config.search.sensitivity = level.to_owned();
        let ticket = state.current_ticket().unwrap();
        state.handle_intent(
            UiIntent::QueryChanged {
                session_id: ticket.session,
                frame_id: ticket.frame,
                query: query.into(),
            },
            NOW,
            WALL,
        );
        state.ranked.iter().any(|item| item.title == "Terminal")
    };
    assert!(finds("high", "termapp"));
    assert!(!finds("high", "trm"));
    assert!(finds("medium", "trml"));
    assert!(!finds("medium", "shell"));
    assert!(finds("low", "prompt"));
}

#[test]
fn hotkey_secondary_resolves_exact_action_before_changing_views() {
    let mut state = launcher();
    let mut row = entry("demo#script");
    row.actions.push(ActionNode {
        id: ActionId("remove".into()),
        title: "Remove".into(),
        destructive: true,
        shortcut: None,
        section: None,
    });
    state
        .set_plugin_entries(&row.plugin_id.clone(), vec![row], WALL)
        .unwrap();
    let session = state.snapshot().session_id;
    assert!(
        state
            .focus_hotkey("builtin.scripts:demo#script#missing", None, NOW, WALL)
            .is_err()
    );
    assert_eq!(state.snapshot().session_id, session);
    let key = "builtin.scripts:demo#script#remove";
    assert!(state.hotkey_available(key));
    let intent = state.focus_hotkey(key, None, NOW, WALL).unwrap().unwrap();
    assert_eq!(state.snapshot().session_id, session);
    assert!(state.handle_intent(intent, NOW, WALL).is_empty());
    assert!(state.snapshot().confirmation.is_some());
    assert!(state.focus_hotkey("context:run", None, NOW, WALL).is_err());
}

#[test]
fn contextual_search_guidance_only_appears_for_idle_empty_queries() {
    fn empty(state: &LauncherState) -> EmptyState {
        let Some(ViewNode::List {
            empty_state: Some(empty),
            ..
        }) = state.snapshot().active_view
        else {
            panic!("expected search list");
        };
        empty
    }

    for (id, example) in [
        ("builtin.files", "report.pdf"),
        ("builtin.notes", "+ Buy train tickets"),
    ] {
        let mut state = launcher();
        state
            .configure_plugins([test_manifest(id)], &HashMap::new())
            .unwrap();
        assert!(state.show(None, NOW, WALL));
        state.push_search_view(PluginId::new(id), "Find…".into(), id == "builtin.notes");
        let ticket = state.active_search().unwrap().0;
        if id == "builtin.notes" {
            assert_eq!(empty(&state).title, "Searching…");
            assert!(state.finish_search(ticket, Err("Unavailable".into())));
            assert_eq!(empty(&state).title, "Search failed");
            assert_eq!(empty(&state).description, "Unavailable");
            assert!(state.refresh_active_search());
            assert!(state.finish_search(state.active_search().unwrap().0, Ok(vec![])));
        }
        let hint = empty(&state);
        assert!(hint.description.contains(example), "{id}: {hint:?}");
        state.handle_intent(
            UiIntent::QueryChanged {
                session_id: ticket.session,
                frame_id: ticket.frame,
                query: "missing".into(),
            },
            NOW,
            WALL,
        );
        assert!(state.finish_search(state.active_search().unwrap().0, Ok(vec![])));
        assert_eq!(empty(&state).title, "No results");
    }
}

#[test]
fn shortcut_manager_groups_repairs_without_changing_action_targets() {
    let owner = "builtin.shortcuts";
    let mut state = LauncherState::new(
        AeroCastConfig::default_for_profile(OsProfile::Macos),
        BackendCapabilities::all(),
    );
    state
        .configure_plugins([test_manifest(owner)], &HashMap::new())
        .unwrap();
    state.show(None, NOW, WALL);
    state.push_search_view(PluginId::new(owner), "Search".into(), true);
    let ticket = state.active_search().unwrap().0;
    let mut rows = ["active", "missing"].map(|key| {
        let mut row = entry(key);
        row.plugin_id = PluginId::new(owner);
        row.stable_key = StableCommandKey::new(owner, key);
        row
    });
    rows[1].payload.insert("group".into(), "Repair".into());
    assert!(state.finish_search(ticket, Ok(rows.into())));
    let Some(ViewNode::List {
        sections,
        selected_index,
        ..
    }) = state.snapshot().active_view
    else {
        panic!()
    };
    assert_eq!(selected_index, Some(0));
    assert_eq!(sections.len(), 2);
    assert_eq!(sections[1].title.as_deref(), Some("Repair"));
    let repair = &sections[1].items[0];
    let Some(CoreEffect::ExecutePluginAction { payload, .. }) =
        state.search_action(&repair.id, &repair.actions[0].id)
    else {
        panic!()
    };
    assert_eq!(payload["path"], "missing");
}

#[test]
fn hotkey_context_uses_only_focused_row_and_preserves_payload() {
    let mut state = launcher();
    state.push_search_view(PluginId::new("builtin.scripts"), "Search".into(), true);
    let ticket = state.active_search().unwrap().0;
    assert!(state.finish_search(ticket, Ok(vec![entry("one"), entry("two")])));
    for key in [
        "context:[builtin.calc]run",
        "context:[builtin.scripts:two]run",
        "context:missing",
    ] {
        assert!(state.focus_hotkey(key, None, NOW, WALL).is_err());
        assert!(state.snapshot().action_panel.is_none());
    }
    for key in [
        "context:run",
        "context:[builtin.scripts]run",
        "context:[builtin.scripts:one]run",
    ] {
        let intent = state.focus_hotkey(key, None, NOW, WALL).unwrap().unwrap();
        assert!(matches!(
            state.handle_intent(intent, NOW, WALL).as_slice(),
            [CoreEffect::ExecutePluginAction { payload, .. }] if payload["path"] == "one"
        ));
    }
    state.hide(false, NOW);
    assert!(state.focus_hotkey("context:run", None, NOW, WALL).is_err());
    assert!(!state.is_visible());
}

#[test]
fn hotkey_settings_scopes_distinguish_rows_with_the_same_action_and_key() {
    let mut state = launcher();
    let owner = PluginId::new("builtin.settings");
    state
        .configure_plugins([test_manifest(owner.as_str())], &HashMap::new())
        .unwrap();
    assert!(state.show(None, NOW, WALL));
    state.push_search_view(owner.clone(), "Settings".into(), true);
    let ticket = state.active_search().unwrap().0;
    let rows = ["clipboard.enabled", "general.example"].map(|path| {
        let mut row = entry(path);
        row.plugin_id = owner.clone();
        row.stable_key = StableCommandKey::new(owner.as_str(), "search");
        row.payload.insert("setting".into(), path.into());
        row.actions[0].id = ActionId("set:true".into());
        row
    });
    assert!(state.finish_search(ticket, Ok(rows.into())));
    let key = "context:[builtin.settings:clipboard.enabled]set:true";
    let OverlayState::Visible { stack, .. } = &state.overlay else {
        panic!()
    };
    assert_eq!(
        stack
            .last()
            .unwrap()
            .context_hotkey_key(&ActionId("set:true".into())),
        key
    );
    assert!(
        state
            .focus_hotkey(
                "context:[builtin.settings:general.example]set:true",
                None,
                NOW,
                WALL
            )
            .is_err()
    );
    let intent = state.focus_hotkey(key, None, NOW, WALL).unwrap().unwrap();
    assert!(matches!(
        state.handle_intent(intent, NOW, WALL).as_slice(),
        [CoreEffect::ExecutePluginAction { payload, .. }] if payload["setting"] == "clipboard.enabled"
    ));
}

#[test]
fn hotkey_system_choices_cannot_switch_targets() {
    use cast_platform::system::SystemAction;
    let mut state = launcher();
    state.system_choices(
        state.active_root_query().unwrap().0,
        vec![
            ("Sleep".into(), SystemAction::Sleep),
            ("Restart".into(), SystemAction::RestartComputer),
        ],
    );
    assert!(state.focus_hotkey("context:1", None, NOW, WALL).is_err());
    assert!(state.snapshot().confirmation.is_none());
    let intent = state
        .focus_hotkey("context:[builtin.system]0", None, NOW, WALL)
        .unwrap()
        .unwrap();
    assert!(state.handle_intent(intent, NOW, WALL).is_empty());
    assert!(state.snapshot().confirmation.is_some());
}

#[test]
fn hotkey_keeps_live_todoist_form_and_resumes_only_its_own_draft() {
    let config = AeroCastConfig::parse_for_profile(
        "[plugins.\"builtin.todoist\"]\nenabled = true",
        OsProfile::Macos,
    )
    .unwrap();
    let mut state = LauncherState::new(config, BackendCapabilities::all());
    let provider = PluginId::new("builtin.todoist");
    state
        .configure_plugins([test_manifest(provider.as_str())], &HashMap::new())
        .unwrap();
    let rows = ["quick-add", "create-task"].map(|name| {
        let mut row = entry(name);
        row.plugin_id = provider.clone();
        row.stable_key = StableCommandKey::new(provider.as_str(), name);
        row.actions[0].id = ActionId("open".into());
        row
    });
    let key = rows[0].stable_key.clone();
    state
        .set_plugin_entries(&provider, rows.into(), WALL)
        .unwrap();
    assert!(state.show(None, NOW, WALL));
    let session_id = state.snapshot().session_id.unwrap();
    let frame_id = state
        .push_form_view(
            provider,
            key.clone(),
            "Quick Add".into(),
            "Add".into(),
            vec![FormField {
                id: "text".into(),
                label: "Task".into(),
                placeholder: String::new(),
                kind: FormFieldKind::Text,
                value: String::new(),
                required: true,
            }],
        )
        .unwrap();
    state.handle_intent(
        UiIntent::FormEditField {
            session_id,
            frame_id,
            field_id: "text".into(),
            value: "Call Sam tomorrow".into(),
        },
        NOW,
        WALL,
    );
    let before = state.snapshot();
    let other = "builtin.todoist:create-task";
    assert!(
        state
            .focus_hotkey(key.as_str(), None, NOW, WALL)
            .unwrap()
            .is_none()
    );
    assert!(state.focus_hotkey(other, None, NOW, WALL).is_err());
    assert_eq!(state.snapshot(), before);

    state.hide(false, NOW);
    assert!(state.focus_hotkey(other, None, NOW, WALL).is_err());
    assert!(!state.is_visible());
    assert!(
        state
            .focus_hotkey(key.as_str(), None, NOW, WALL)
            .unwrap()
            .is_none()
    );
    let restored = state.snapshot();
    assert_ne!(restored.session_id, Some(session_id));
    assert!(
        matches!(restored.active_view, Some(ViewNode::Form { fields, .. })
        if fields[0].value == "Call Sam tomorrow")
    );
}

#[test]
fn native_editor_root_typeahead_continues_only_the_transferred_chain() {
    for prefix in ["", "files"] {
        let mut s = launcher();
        let (root, _) = s.active_root_query().unwrap();
        s.handle_intent(UiIntent::QueryChanged {
            session_id: root.session, frame_id: root.frame, query: prefix.into(),
        }, NOW, WALL);
        s.push_search_view(PluginId::new("builtin.scripts"), "Search".into(), true);
        let edit = |serial, before: &str, after: &str, panel_revision| UiIntent::ReplaceQuery {
            session_id: root.session, frame_id: root.frame, panel_revision, serial,
            expected: format!("{prefix}{before}"), query: format!("{prefix}{after}"), typed: true,
        };
        s.handle_intent(edit(1, "", "x", None), NOW, WALL);
        s.handle_intent(edit(2, "x", "xy", None), NOW, WALL);
        assert_eq!(s.active_search().unwrap().2, "xy");
        s.handle_intent(edit(3, "xy", "xyz", Some(42)), NOW, WALL);
        s.handle_intent(edit(4, "xy", "xyz", None), NOW, WALL);
        s.handle_intent(edit(5, "", "x", None), NOW, WALL);
        assert_eq!(s.active_search().unwrap().2, "xy");
    }
}

#[test]
fn native_editor_only_transfers_typing_from_the_matching_root_query() {
    for (revision, expected, result) in [(Some(9), "", ""), (None, "stale", ""), (None, "", "x")] {
        let mut state = launcher();
        let (root, _) = state.active_root_query().unwrap();
        state.push_search_view(PluginId::new("builtin.scripts"), "Search".into(), true);
        state.handle_intent(UiIntent::ReplaceQuery {
            session_id: root.session, frame_id: root.frame, panel_revision: revision,
            serial: 1, expected: expected.into(), query: format!("{expected}x"), typed: true,
        }, NOW, WALL);
        assert_eq!(state.active_search().unwrap().2, result);
    }
}

#[test]
fn native_editor_scopes_panel_edits_to_the_opening_revision() {
    let mut state = launcher();
    state.push_detail(PluginId::new("builtin.scripts"), "Result".into(), "content".into(), vec![]);
    let snap = state.snapshot();
    let session_id = snap.session_id.unwrap();
    let Some(ViewNode::Detail { frame_id, .. }) = snap.active_view else { panic!() };
    let toggle = UiIntent::ToggleActionPanel { session_id, frame_id };
    state.handle_intent(toggle.clone(), NOW, WALL);
    let revision = state.snapshot().action_panel.unwrap().revision;
    let edit = |serial| UiIntent::ReplaceQuery {
        session_id, frame_id, serial, panel_revision: Some(revision),
        expected: String::new(), query: "copy".into(), typed: false,
    };
    state.handle_intent(edit(1), NOW, WALL);
    assert_eq!(state.snapshot().action_panel.unwrap().filter_query, "copy");
    state.handle_intent(toggle.clone(), NOW, WALL);
    state.handle_intent(toggle, NOW, WALL);
    state.handle_intent(edit(2), NOW, WALL);
    assert!(state.snapshot().action_panel.unwrap().filter_query.is_empty());
}

#[test]
fn native_editor_rejects_stale_replacements_and_acknowledges_them() {
    let mut state = launcher();
    let (ticket, _) = state.active_root_query().unwrap();
    let edit = |serial, expected: &str, query: &str| UiIntent::ReplaceQuery {
        session_id: ticket.session, frame_id: ticket.frame, serial,
        panel_revision: None, expected: expected.into(), query: query.into(), typed: true,
    };
    for intent in [edit(1, "", "ab"), edit(2, "ab", "axb"), edit(3, "ab", "stale")] {
        state.handle_intent(intent, NOW, WALL);
    }
    assert_eq!(state.active_root_query().unwrap().1, "axb");
    assert_eq!(state.snapshot().edit_ack, 3);
}

#[test]
fn queued_key_edits_compose_without_intervening_snapshots() {
    let mut state = launcher();
    let (ticket, _) = state.active_root_query().unwrap();
    let edit = |insert: Option<&str>| UiIntent::EditQuery {
        session_id: ticket.session,
        frame_id: ticket.frame,
        panel: false,
        insert: insert.map(str::to_owned),
    };
    for intent in [
        edit(Some("ab")),
        edit(Some("文")),
        edit(None),
        edit(Some("c")),
    ] {
        state.handle_intent(intent, NOW, WALL);
    }
    assert_eq!(state.active_root_query().unwrap().1, "abc");
    state.hide(false, NOW);
    state.show(None, NOW, WALL);
    state.handle_intent(edit(Some("stale")), NOW, WALL);
    assert_eq!(state.active_root_query().unwrap().1, "abc");
}

#[test]
fn clear_query_timeout_uses_elapsed_hidden_time_and_a_fresh_ticket() {
    for (seconds, elapsed_ms, expected) in [
        (2, 1_999, "文"),
        (2, 2_000, ""),
        (2, 2_001, ""),
        (0, 0, ""),
        (u64::MAX, 60_000, "文"),
    ] {
        let mut state = launcher();
        state.config.general.clear_query_after_hide_secs = seconds;
        edit(&mut state, "文");
        let previous = state.active_root_query().unwrap().0;
        state.hide(false, SimInstant(5_000));
        assert!(state.snapshot().active_view.is_none());
        assert!(state.show(None, SimInstant(5_000 + elapsed_ms), SimWallTime(0)));
        let (ticket, query) = state.active_root_query().unwrap();
        assert_ne!(ticket.session, previous.session);
        assert_ne!(ticket.frame, previous.frame);
        assert_ne!(ticket.generation, previous.generation);
        assert_eq!(query, expected, "{seconds}s, {elapsed_ms}ms hidden");
    }
}

#[test]
fn clear_query_timeout_survives_blur_bounce_but_lock_purges_it() {
    let mut state = launcher();
    edit(&mut state, "private");
    state.hide(true, NOW);
    assert!(!state.show(None, SimInstant(150), WALL));
    assert!(state.show(None, SimInstant(300), WALL));
    assert_eq!(state.active_root_query().unwrap().1, "private");
    state.hide(false, SimInstant(400));
    state.on_session_locked();
    state.on_session_unlocked();
    assert!(state.show(None, SimInstant(500), WALL));
    assert_eq!(state.active_root_query().unwrap().1, "");
}

#[test]
fn clear_query_timeout_duplicate_hide_does_not_restart_the_clock() {
    let mut state = launcher();
    edit(&mut state, "fresh");
    state.hide(false, SimInstant(1_000));
    state.hide(false, SimInstant(29_000));
    assert!(state.show(None, SimInstant(31_000), WALL));
    assert_eq!(state.active_root_query().unwrap().1, "");
}

#[test]
fn clear_query_timeout_does_not_resume_a_subview_launcher_query() {
    let mut state = launcher();
    edit(&mut state, "Search Files");
    state.push_search(PluginId::new("builtin.scripts"), "Find…".into());
    assert!(state.active_search().is_some());
    state.hide(false, NOW);
    assert!(state.show(None, SimInstant(101), WALL));
    assert_eq!(state.active_root_query().unwrap().1, "");
}

#[test]
fn clear_query_timeout_reranks_the_new_catalog_without_reusing_results() {
    let mut state = launcher();
    let pid = PluginId::new("builtin.scripts");
    state
        .set_plugin_entries(&pid, vec![entry("Bravo old")], WALL)
        .unwrap();
    edit(&mut state, "bravo");
    state.hide(false, NOW);
    state
        .set_plugin_entries(&pid, vec![entry("Alpha"), entry("Bravo new")], WALL)
        .unwrap();
    assert!(state.show(None, SimInstant(101), WALL));
    assert_eq!(first(&state).title, "Bravo new");
    assert_eq!(state.active_root_query().unwrap().1, "bravo");
}

fn first(state: &LauncherState) -> ListItem {
    let Some(ViewNode::List { sections, .. }) = state.snapshot().active_view else {
        panic!()
    };
    sections[0].items[0].clone()
}

fn edit(state: &mut LauncherState, query: &str) {
    let (t, _) = state.active_root_query().unwrap();
    state.handle_intent(
        UiIntent::QueryChanged {
            session_id: t.session,
            frame_id: t.frame,
            query: query.into(),
        },
        NOW,
        WALL,
    );
}

#[test]
fn unicode_root_search_uses_the_same_case_for_ranking_and_matching() {
    let mut state = launcher();
    let editor = entry("Éditeur");
    let mut other = entry("Mon Éditeur");
    other.priority = 100;
    other.keywords = vec!["ПЕЧАТЬ".into()];
    other.category = "Tools Überwachung".into();
    other.subtitle = Some("Résumé".into());
    state.config.aliases.insert(other.stable_key.0.clone(), "ÉD".into());
    state.set_plugin_entries(
        &editor.plugin_id, vec![other.clone(), editor.clone()], WALL,
    ).unwrap();
    for query in ["édi", "ÉDI", "éDtR"] {
        edit(&mut state, query);
        assert_eq!(first(&state).title, editor.title, "{query}");
    }
    for query in ["éd", "печ", "üb"] {
        edit(&mut state, query);
        assert_eq!(first(&state).title, other.title, "{query}");
    }
    state.config.search.sensitivity = "high".into();
    edit(&mut state, "édi");
    assert_eq!(first(&state).title, editor.title);
    edit(&mut state, "печ");
    assert_eq!(first(&state).title, other.title);
    edit(&mut state, "éDtR");
    assert!(state.ranked.is_empty());
    state.config.search.sensitivity = "low".into();
    edit(&mut state, "RÉSU");
    assert_eq!(first(&state).title, other.title);
}

#[test]
fn unicode_fuzzy_matches_preserve_boundaries_and_scalar_positions() {
    assert_eq!(fuzzy_score("édi", "Éditeur"), fuzzy_score("edi", "Editeur"));
    assert_eq!(fuzzy_score("éT", "ÉdiTeur"), fuzzy_score("et", "EdiTeur"));
    // The greedy ASCII scorer matches the first s, in "Visual".
    assert_eq!(fuzzy_score("vsc", "Visual Studio Code"), Some(59));
    assert!(fuzzy_score("дк", "Документ").is_some());
    assert!(fuzzy_score("ΟΣ", "Οσμή").is_some());
    assert!(fuzzy_score("strasse", "Straße").is_some());
    assert!(fuzzy_score("İ", "İstanbul").is_some());
    assert!(fuzzy_score("édi", "Editor").is_none());
}

#[test]
fn unicode_picker_matches_prefix_postings_and_terms_across_fields() {
    let mut state = launcher();
    let mut manifest = test_manifest("builtin.scripts");
    manifest.commands.push(cast_plugin_api::CommandContribution {
        id: "picker".into(),
        title: "Picker".into(),
        subtitle: None,
        mode: cast_plugin_api::CommandMode::RootItemProvider,
        keywords: vec![],
        prefix: Some("Émo".into()),
        interval_secs: None,
        arguments: vec![],
        preferences: vec![],
    });
    let pid = manifest.id.clone();
    state.configure_plugins([manifest], &HashMap::new()).unwrap();
    let mut picker = entry("picker");
    picker.actions[0].id = ActionId("open".into());
    let mut row = entry("Étoile");
    row.keywords = vec!["LUMIÈRE".into()];
    row.payload.insert("picker_exact".into(), "Ástre".into());
    state.set_plugin_entries(&pid, vec![picker, row], WALL).unwrap();
    state.show(None, NOW, WALL);
    for q in ["lumière", "ástre", "éMO éto MIÈ", "Émo LUMIÈRE"] {
        edit(&mut state, q);
        assert_eq!(first(&state).title, "Étoile", "{q}");
    }
    edit(&mut state, "éto");
    assert!(state.ranked.is_empty(), "picker children still require an exact root match");
}

#[test]
fn command_panel_offers_direct_alias_and_shortcut_editors_for_the_selected_command() {
    for (query, alias) in [("keyword", true), ("shortcut", false)] {
        let mut state = launcher();
        state.configure_plugins(
            [test_manifest("builtin.scripts"), test_manifest("builtin.shortcuts")],
            &HashMap::new(),
        ).unwrap();
        let row = entry("Example");
        let key = row.stable_key.0.clone();
        state.set_plugin_entries(&row.plugin_id.clone(), vec![row], WALL).unwrap();
        state.show(None, NOW, WALL);
        edit(&mut state, "Example");
        let (ticket, _) = state.active_root_query().unwrap();
        let session_id = ticket.session;
        state.handle_intent(UiIntent::ToggleActionPanel {
            session_id, frame_id: ticket.frame,
        }, NOW, WALL);
        state.handle_intent(UiIntent::ActionPanelQueryChanged {
            session_id, query: query.into(),
        }, NOW, WALL);
        let panel = state.snapshot().action_panel.unwrap();
        assert_eq!(panel.actions.len(), 1);
        let run = panel.run_selected(session_id).unwrap();
        assert!(state.handle_intent(run, NOW, WALL).is_empty());
        let recorder = state.snapshot().action_panel.unwrap().recorder.unwrap();
        assert_eq!(recorder.key, key);
        assert_eq!(recorder.alias, alias);
    }
}

#[test]
fn nested_picker_preserves_parent_and_rejects_cross_provider_and_stale_results() {
    let mut state = launcher();
    let owner = PluginId::new("builtin.scripts");
    state.push_search_view(owner.clone(), "Scripts".into(), true);
    let parent = state.active_search().unwrap().0;
    assert!(state.finish_search(parent, Ok(vec![entry("demo")])));
    state.push_search_view(PluginId::new("builtin.calc"), "Other".into(), false);
    assert_eq!(state.active_search().unwrap().0, parent);
    state.push_search_view(owner, "Choose…".into(), true);
    let child = state.active_search().unwrap().0;
    assert_ne!(child.frame, parent.frame);
    state.handle_intent(UiIntent::Escape { session_id: child.session }, NOW, WALL);
    assert!(!state.finish_search(child, Ok(vec![entry("late")])));
    assert_eq!(first(&state).title, "demo");
}

#[test]
fn form_submission_preserves_originating_action_outside_user_fields() {
    let mut state = launcher();
    let session_id = state.visible_session().unwrap();
    let action = ActionId("named-note".into());
    let frame_id = state.push_action_form(
        PluginId::new("builtin.scripts"), entry("demo").stable_key,
        Some(action.clone()), "Note".into(), "Create".into(), vec![],
    ).unwrap();
    let effects = state.handle_intent(UiIntent::FormSubmit { session_id, frame_id }, NOW, WALL);
    assert!(matches!(effects.as_slice(), [CoreEffect::SubmitPluginForm {
        action_id: Some(id), values, ..
    }] if id == &action && values.is_empty()));
}

#[test]
fn home_app_verbs_match_phrases_and_rank_pins_then_usage() {
    let mut state = LauncherState::new(
        AeroCastConfig::default_for_profile(OsProfile::Macos),
        BackendCapabilities::all(),
    );
    state
        .configure_plugins(
            [
                test_manifest("builtin.apps"),
                test_manifest("builtin.favorites"),
            ],
            &HashMap::new(),
        )
        .unwrap();
    let apps = PluginId::new("builtin.apps");
    let mut app = entry("Obsidian");
    app.plugin_id = apps.clone();
    app.stable_key = StableCommandKey::new("builtin.apps", "obsidian");
    app.category = "Application".into();
    app.payload = BTreeMap::from([("app_id".into(), "obsidian".into())]);
    let verb = |name: &str| {
        let mut row = app.clone();
        row.stable_key = StableCommandKey::new("builtin.apps", &format!("{name}.note"));
        row.category = "App Command".into();
        row.title = "New Note".into();
        row.keywords = vec!["Create Note".into(), "Écrire Mémo".into()];
        row.payload = BTreeMap::from([
            ("app_id".into(), name.into()),
            ("app_name".into(), name.into()),
            ("app_command".into(), "new-note".into()),
        ]);
        row
    };
    let obsidian = verb("Obsidian");
    let mut named = obsidian.clone();
    named.stable_key = StableCommandKey::new("builtin.apps", "obsidian#named");
    named.title = "New Named Note".into();
    named.payload.insert("app_command".into(), "named".into());
    let other = verb("Alpha");
    let used = obsidian.stable_key.clone();
    let pinned = other.stable_key.clone();
    state
        .set_plugin_entries(&apps, vec![app, obsidian, other, named.clone()], WALL)
        .unwrap();
    state.record_usage(&used, WALL);
    state.show(None, NOW, WALL);
    assert_eq!(state.ranked.len(), 1);
    assert_eq!(first(&state).title, "Obsidian");
    for query in [
        "create note",
        "new note",
        "obsidian note",
        "note obsidian",
        "MÉMO écrire",
    ] {
        edit(&mut state, query);
        assert_eq!(first(&state).stable_key, used, "{query}");
    }
    state.set_favorites(vec![pinned.0.clone()]);
    edit(&mut state, "create note");
    assert_eq!(first(&state).stable_key, pinned);
    edit(&mut state, "");
    assert_eq!(first(&state).stable_key, pinned);
    assert_eq!(state.ranked.len(), 2);
    state.set_favorites(vec![used.0.clone()]);
    edit(&mut state, "OBSIDIAN");
    assert_eq!(first(&state).title, "Obsidian");
    state.set_favorites(vec![named.stable_key.0]);
    edit(&mut state, "new note");
    assert_eq!(first(&state).stable_key, used);
}

#[test]
fn app_menu_and_home_share_dispatch_usage_and_disable_policy() {
    let mut state = launcher();
    let apps = PluginId::new("builtin.apps");
    state.configure_plugins([test_manifest("builtin.apps")], &HashMap::new()).unwrap();
    let mut app = entry("Obsidian");
    app.plugin_id = apps.clone();
    app.stable_key = StableCommandKey::new("builtin.apps", "obsidian");
    app.payload = BTreeMap::from([("app_id".into(), "obsidian".into())]);
    let action = ActionId("new-note".into());
    let mut verb = app.clone();
    let binding = "builtin.apps:obsidian#new-note";
    verb.stable_key = StableCommandKey(binding.into());
    verb.title = "Create Note".into();
    verb.actions[0].id = action.clone();
    verb.payload.insert("app_command".into(), action.0.clone());
    verb.payload.insert("app_name".into(), app.title.clone());
    app.actions.push(verb.actions[0].clone());
    let rows = vec![app.clone(), verb.clone()];
    state.set_plugin_entries(&apps, rows.clone(), WALL).unwrap();
    state.show(None, NOW, WALL);
    edit(&mut state, "obsidian");
    let ticket = state.active_root_query().unwrap().0;
    let menu = UiIntent::Activate {
        session_id: ticket.session,
        frame_id: ticket.frame,
        target_item_id: first(&state).id.clone(),
        action_id: action.clone(),
    };
    let check = |effects: Vec<CoreEffect>| {
        assert!(effects.iter().any(|e| matches!(e,
            CoreEffect::ExecutePluginAction { stable_key, action_id, payload, .. }
            if stable_key == &verb.stable_key && action_id == &action && payload == &verb.payload)));
        assert!(effects.iter().any(|e| matches!(e,
            CoreEffect::PersistFrecency { stable_key, .. } if stable_key == &verb.stable_key)));
    };
    check(state.handle_intent(menu, NOW, WALL));
    let direct = state.focus_hotkey(binding, None, NOW, WALL).unwrap().unwrap();
    check(state.handle_intent(direct, NOW, WALL));
    state.config.search.disabled_commands.insert(binding.into());
    state.set_plugin_entries(&apps, rows.clone(), WALL).unwrap();
    assert!(!state.hotkey_available(binding));
    assert_eq!(state.entries[state.by_key[&app.stable_key]].actions.len(), 1);
    state.config.search.disabled_commands.clear();
    state.config.search.excluded_apps.push("obsidian".into());
    state.set_plugin_entries(&apps, rows, WALL).unwrap();
    assert!(!state.hotkey_available(binding));
    assert!(!state.hotkey_available(app.stable_key.as_str()));
}

#[test]
fn stale_keyboard_target_cannot_run_after_selection_or_reranking() {
    let mut s = launcher();
    s.set_plugin_entries(
        &PluginId::new("builtin.scripts"),
        vec![entry("aa"), entry("ab")],
        WALL,
    )
    .unwrap();
    let Some(ViewNode::List {
        frame_id, view_gen, ..
    }) = s.snapshot().active_view
    else {
        panic!()
    };
    let session_id = s.snapshot().session_id.unwrap();
    let enter = UiIntent::ActivateSelection {
        session_id,
        frame_id,
        view_gen,
        target_item_id: first(&s).id,
        action_id: ActionId("run".into()),
    };
    s.handle_intent(
        UiIntent::MoveSelection {
            session_id,
            frame_id,
            view_gen,
            delta: 1,
        },
        NOW,
        WALL,
    );
    assert!(s.handle_intent(enter.clone(), NOW, WALL).is_empty());
    edit(&mut s, "aa");
    assert!(s.handle_intent(enter, NOW, WALL).is_empty());
}

#[test]
fn dispatch_is_bound_to_the_displayed_revision() {
    for reverse in [true, false] {
        let mut s = launcher();
        let a = entry("Alpha/run.sh");
        let b = entry("Bravo/run.sh");
        let pid = b.plugin_id.clone();
        let mut rows = vec![a.clone(), b.clone()];
        if reverse {
            rows.reverse();
        }
        s.set_plugin_entries(&pid, rows, WALL).unwrap();
        let mut duplicate = a;
        duplicate.stable_key = b.stable_key.clone();
        assert!(
            s.set_plugin_entries(&pid, vec![duplicate, b.clone()], WALL)
                .is_err()
        );
        edit(&mut s, "Bravo");
        let t = s.active_root_query().unwrap().0;
        let run = UiIntent::Activate {
            session_id: t.session,
            frame_id: t.frame,
            target_item_id: first(&s).id,
            action_id: ActionId("run".into()),
        };
        let effects = s.handle_intent(run.clone(), NOW, WALL);
        assert!(
            matches!(effects.last(), Some(CoreEffect::ExecutePluginAction { payload, .. })
            if payload["path"] == "Bravo/run.sh")
        );
        let mut changed = b;
        changed.payload.insert("path".into(), "new".into());
        s.set_plugin_entries(&pid, vec![changed], WALL).unwrap();
        assert!(s.handle_intent(run, NOW, WALL).is_empty());
    }
}

#[test]
fn reload_invalidates_confirmation_and_previous_session() {
    let mut s = launcher();
    let mut row = entry("test");
    let pid = row.plugin_id.clone();
    row.actions[0].destructive = true;
    s.set_plugin_entries(&pid, vec![row], WALL).unwrap();
    let t = s.active_root_query().unwrap().0;
    s.handle_intent(
        UiIntent::Activate {
            session_id: t.session,
            frame_id: t.frame,
            target_item_id: first(&s).id,
            action_id: ActionId("run".into()),
        },
        NOW,
        WALL,
    );
    let confirm_gen = s.snapshot().confirmation.unwrap().confirm_gen;
    s.handle_intent(
        UiIntent::ConfirmationToggleFocus {
            session_id: t.session,
            confirm_gen,
        },
        NOW,
        WALL,
    );
    let cfg = AeroCastConfig::parse_for_profile(
        "[plugins.\"builtin.scripts\"]\nenabled=false",
        OsProfile::Macos,
    )
    .unwrap();
    let mut staged = LauncherState::new(cfg, BackendCapabilities::all());
    staged
        .configure_plugins([test_manifest("builtin.scripts")], &HashMap::new())
        .unwrap();
    s.install_catalog(staged, NOW, WALL);
    assert!(!s.plugins().is_active(&pid));
    assert_ne!(s.snapshot().session_id, Some(t.session));
    assert!(s.snapshot().confirmation.is_none());
    assert!(
        s.handle_intent(
            UiIntent::ConfirmationConfirm {
                session_id: t.session,
                confirm_gen,
            },
            SimInstant(1000),
            WALL
        )
        .is_empty()
    );
}

#[test]
fn late_results_and_forged_inline_owners_cannot_replace_rows() {
    let mut s = launcher();
    let row = entry("test");
    s.set_plugin_entries(&row.plugin_id, vec![row.clone()], WALL)
        .unwrap();
    edit(&mut s, "test");
    let old = s.active_root_query().unwrap().0;
    let pid = PluginId::new("builtin.calc");
    let mut result = InlineProviderResult {
        plugin_id: pid.clone(),
        item: first(&s),
        copy_value: "old".into(),
        action_values: BTreeMap::new(),
    };
    let snap = s.snapshot();
    s.set_inline_results(old, [(pid.clone(), Some(result.clone()))]);
    assert_eq!(snap, s.snapshot());
    result.item.stable_key = StableCommandKey::new("builtin.calc", "inline");
    s.hide(false, NOW);
    s.show(None, NOW, WALL);
    let fresh = s.active_root_query().unwrap().0;
    assert_ne!(old.generation, fresh.generation);
    let before = s.snapshot();
    s.set_inline_results(old, [(pid.clone(), Some(result.clone()))]);
    assert_eq!(before, s.snapshot());
    s.set_inline_results(fresh, [(pid.clone(), Some(result.clone()))]);
    assert_eq!(first(&s).stable_key, result.item.stable_key);
    s.on_session_locked();
    let purge_epoch = s.lock_epoch();
    s.on_session_unlocked();
    assert!(s.lock_epoch() > purge_epoch);
    s.show(None, NOW, WALL);
    s.set_inline_results(fresh, [(pid, Some(result))]);
    assert_eq!(first(&s).stable_key, row.stable_key);
}

#[test]
fn inline_completion_cannot_retarget_a_panel_or_a_queued_return() {
    let mut s = launcher();
    let row = entry("test");
    s.set_plugin_entries(&row.plugin_id, vec![row.clone()], WALL).unwrap();
    edit(&mut s, "test");
    let ticket = s.active_root_query().unwrap().0;
    let local = first(&s);
    let Some(ViewNode::List { view_gen, .. }) = s.snapshot().active_view else {
        panic!("expected root list");
    };
    let pid = PluginId::new("builtin.calc");
    let mut answer = InlineProviderResult {
        plugin_id: pid.clone(),
        item: local.clone(),
        copy_value: "answer".into(),
        action_values: BTreeMap::new(),
    };
    answer.item.stable_key = StableCommandKey::new(pid.as_str(), "inline");
    answer.item.actions[0].id = ActionId("copy".into());
    let toggle = || UiIntent::ToggleActionPanel {
        session_id: ticket.session,
        frame_id: ticket.frame,
    };
    s.handle_intent(toggle(), NOW, WALL);
    let panel = s.snapshot();
    assert!(panel.action_panel.is_some());
    assert!(!s.set_inline_results(ticket, [(pid.clone(), Some(answer.clone()))]));
    assert_eq!(s.snapshot(), panel);
    s.handle_intent(toggle(), NOW, WALL);
    assert!(s.set_inline_results(ticket, [(pid.clone(), Some(answer.clone()))]));
    let old_answer = first(&s);
    assert_eq!(old_answer.stable_key, answer.item.stable_key);
    let queued_return = UiIntent::ActivateSelection {
        session_id: ticket.session,
        frame_id: ticket.frame,
        view_gen,
        target_item_id: local.id,
        action_id: local.actions[0].id.clone(),
    };
    assert!(s.handle_intent(queued_return, NOW, WALL).is_empty());

    edit(&mut s, "another");
    edit(&mut s, "test");
    assert!(!s.set_inline_results(ticket, [(pid.clone(), Some(answer.clone()))]));
    let fresh = s.active_root_query().unwrap().0;
    assert!(s.set_inline_results(fresh, [(pid, Some(answer))]));
    let stale_click = UiIntent::Activate {
        session_id: ticket.session,
        frame_id: ticket.frame,
        target_item_id: old_answer.id,
        action_id: ActionId("copy".into()),
    };
    assert!(s.handle_intent(stale_click, NOW, WALL).is_empty());
    assert!(s.is_visible());
}

#[test]
fn only_authorized_unambiguous_replacements_suppress_providers() {
    let mut registry = PluginRegistry::default();
    let a = test_manifest("builtin.apps");
    let mut b = test_manifest("ext.other");
    b.runtime = PluginRuntimeKind::Stdio;
    b.capabilities.clipboard_write = true;
    b.replaces = Some(a.id.clone());
    registry.register(b.clone(), true, 0).unwrap();
    registry.register(a.clone(), true, 0).unwrap();
    assert!(registry.is_active(&a.id));
    registry
        .approve_capabilities(&b.id, b.capabilities.canonical_hash())
        .unwrap();
    assert!(!registry.is_active(&a.id));
    let mut c = test_manifest("builtin.third");
    c.replaces = Some(a.id.clone());
    assert!(registry.register(c, true, 0).is_err());
    let mut cycle = a.clone();
    cycle.replaces = Some(b.id.clone());
    assert!(registry.register(cycle, true, 0).is_err());
    registry.register(b, false, 0).unwrap();
    assert!(registry.is_active(&a.id));
}

#[test]
fn detail_panel_and_enter_copy_once_and_reject_stale_frames() {
    let mut s = launcher();
    s.push_detail(
        PluginId::new("builtin.scripts"),
        "Result".into(),
        "content".into(),
        vec![],
    );
    let session_id = s.snapshot().session_id.unwrap();
    let Some(ViewNode::Detail { frame_id, .. }) = s.snapshot().active_view else {
        panic!()
    };
    let enter = UiIntent::Activate {
        session_id,
        frame_id,
        target_item_id: ItemId("detail".into()),
        action_id: ActionId("copy".into()),
    };
    let direct = s.handle_intent(enter.clone(), NOW, WALL);
    s.handle_intent(
        UiIntent::ToggleActionPanel {
            session_id,
            frame_id,
        },
        NOW,
        WALL,
    );
    for ch in ["c", "o"] {
        s.handle_intent(
            UiIntent::EditQuery {
                session_id,
                frame_id,
                panel: true,
                insert: Some(ch.into()),
            },
            NOW,
            WALL,
        );
    }
    assert_eq!(s.snapshot().action_panel.unwrap().filter_query, "co");
    let run = s
        .snapshot()
        .action_panel
        .unwrap()
        .run_selected(session_id)
        .unwrap();
    let panel = s.handle_intent(run, NOW, WALL);
    for effects in [direct, panel] {
        assert!(
            matches!(effects.as_slice(), [CoreEffect::CopyToClipboard { text, .. }] if text == "content")
        );
    }
    s.handle_intent(UiIntent::Escape { session_id }, NOW, WALL);
    assert!(s.handle_intent(enter, NOW, WALL).is_empty());
}

#[test]
fn detail_with_actions_confirms_destructive_executes_plugin_and_pops_on_done() {
    let mut s = launcher();
    let owner = PluginId::new("builtin.uninstaller");
    let key = StableCommandKey::new("builtin.uninstaller", "search");
    let mut payload = BTreeMap::new();
    payload.insert("app_id".into(), "com.example.Demo".into());
    payload.insert("name".into(), "Demo".into());
    payload.insert("path".into(), "/Applications/Demo.app".into());

    s.push_detail_with_actions(
        owner.clone(),
        Some(key.clone()),
        "Uninstall Demo".into(),
        "Moving **Demo** to Trash.".into(),
        vec![("Application".into(), "Demo".into())],
        vec![
            ActionNode {
                id: ActionId("uninstall".into()),
                title: "Move to Trash".into(),
                shortcut: Some("Enter".into()),
                destructive: true,
                section: Some("Danger".into()),
            },
            ActionNode {
                id: ActionId("copy".into()),
                title: "Copy Details".into(),
                shortcut: Some("Mod+Enter".into()),
                destructive: false,
                section: None,
            },
        ],
        payload.clone(),
    );

    let session_id = s.snapshot().session_id.unwrap();
    let Some(ViewNode::Detail {
        frame_id, actions, ..
    }) = s.snapshot().active_view
    else {
        panic!("expected Detail view");
    };
    assert_eq!(actions.len(), 2);
    assert_eq!(actions[0].id.0, "uninstall");
    assert!(s.active_detail_ticket().is_some());
    assert_eq!(s.active_action_ticket(), s.active_detail_ticket());

    // Activating the destructive primary action requests confirmation first (I6).
    let effects = s.handle_intent(
        UiIntent::Activate {
            session_id,
            frame_id,
            target_item_id: ItemId("detail".into()),
            action_id: ActionId("uninstall".into()),
        },
        NOW,
        WALL,
    );
    assert!(effects.is_empty());
    let confirm = s
        .snapshot()
        .confirmation
        .expect("destructive detail action must ask confirmation");
    assert_eq!(confirm.confirm_label, "Move to Trash");
    assert_eq!(confirm.focus, ConfirmFocus::Cancel);

    // Toggle focus and confirm after the 500ms dwell guard.
    s.handle_intent(
        UiIntent::ConfirmationToggleFocus {
            session_id,
            confirm_gen: confirm.confirm_gen,
        },
        SimInstant(NOW.0 + 100),
        WALL,
    );
    let effects = s.handle_intent(
        UiIntent::ConfirmationConfirm {
            session_id,
            confirm_gen: confirm.confirm_gen,
        },
        SimInstant(NOW.0 + 600),
        WALL,
    );
    assert!(matches!(
        effects.as_slice(),
        [CoreEffect::ExecutePluginAction {
            plugin_id,
            stable_key,
            action_id,
            payload: p,
            fallback_text: None,
        }] if *plugin_id == owner
            && *stable_key == key
            && action_id.0 == "uninstall"
            && *p == payload
    ));

    // Secondary action runs copy directly without confirmation.
    let copy_effects = s.handle_intent(
        UiIntent::ActivateSecondary {
            session_id,
            frame_id,
            target_item_id: ItemId("detail".into()),
        },
        SimInstant(NOW.0 + 700),
        WALL,
    );
    assert!(matches!(
        copy_effects.as_slice(),
        [CoreEffect::CopyToClipboard { text, .. }] if text == "Moving **Demo** to Trash."
    ));

    // Popping the detail frame returns cleanly to root search.
    assert!(s.pop_detail_frame(session_id, frame_id));
    assert!(s.active_detail_ticket().is_none());
}

#[test]
fn enter_on_inline_item_reopens_at_home_while_blur_restores_query() {
    let mut state = launcher();
    edit(&mut state, "2+2");
    let (ticket, _) = state.active_root_query().unwrap();
    let item_id = ItemId("calc:2+2".into());
    let stable_key = StableCommandKey::new("builtin.calc", "result");
    let calc = PluginId::new("builtin.calc");
    state.set_inline_results(
        ticket,
        [(
            calc.clone(),
            Some(InlineProviderResult {
                plugin_id: calc,
                item: ListItem {
                    id: item_id.clone(),
                    stable_key,
                    title: "4".into(),
                    subtitle: Some("Calculator".into()),
                    icon: IconSpec::Emoji("=".into()),
                    accessories: vec![],
                    actions: vec![ActionNode {
                        id: ActionId("copy".into()),
                        title: "Copy Answer".into(),
                        shortcut: Some("Enter".into()),
                        destructive: false,
                        section: None,
                    }],
                },
                copy_value: "4".into(),
                action_values: BTreeMap::new(),
            }),
        )],
    );

    // Pressing Enter completes the inline action and hides.
    let rendered = first(&state);
    let effects = state.handle_intent(
        UiIntent::Activate {
            session_id: ticket.session,
            frame_id: ticket.frame,
            target_item_id: rendered.id,
            action_id: ActionId("copy".into()),
        },
        SimInstant(200),
        WALL,
    );
    assert!(matches!(
        effects.as_slice(),
        [CoreEffect::CopyToClipboard { text, .. }] if text == "4"
    ));
    assert!(!state.is_visible());

    // Reopening immediately after completing an action must land back at home.
    assert!(state.show(None, SimInstant(250), WALL));
    assert_eq!(state.active_root_query().unwrap().1, "");

    // Typing a query and clicking away (BlurHide) without acting must restore it.
    edit(&mut state, "unfinished");
    state.handle_intent(UiIntent::BlurHide, SimInstant(300), WALL);
    assert!(!state.is_visible());
    assert!(state.show(None, SimInstant(600), WALL));
    assert_eq!(state.active_root_query().unwrap().1, "unfinished");
}

#[test]
fn completed_action_resets_next_open_unless_root_query_is_edited_again() {
    let mut state = launcher();
    edit(&mut state, "confetti");
    state.mark_action_completed();
    state.handle_intent(UiIntent::BlurHide, SimInstant(200), WALL);
    assert!(state.show(None, SimInstant(500), WALL));
    assert_eq!(state.active_root_query().unwrap().1, "");

    // Editing root query after a completed action starts a fresh unfinished action.
    edit(&mut state, "confetti");
    state.mark_action_completed();
    edit(&mut state, "safari");
    state.handle_intent(UiIntent::BlurHide, SimInstant(600), WALL);
    assert!(state.show(None, SimInstant(900), WALL));
    assert_eq!(state.active_root_query().unwrap().1, "safari");
}

#[test]
fn clear_saved_state_for_session_only_clears_matching_hidden_session() {
    let mut state = launcher();
    edit(&mut state, "safari");
    let first_session = state.active_root_query().unwrap().0.session_id();
    // Simulate BlurHide racing before async worker completion.
    state.handle_intent(UiIntent::BlurHide, SimInstant(200), WALL);
    state.clear_saved_state_for_session(first_session);
    assert!(state.show(None, SimInstant(500), WALL));
    assert_eq!(state.active_root_query().unwrap().1, "");

    // Stale completion for first_session must not wipe a newer session's saved query.
    edit(&mut state, "new search");
    state.handle_intent(UiIntent::BlurHide, SimInstant(600), WALL);
    state.clear_saved_state_for_session(first_session);
    assert!(state.show(None, SimInstant(900), WALL));
    assert_eq!(state.active_root_query().unwrap().1, "new search");

    // Matching session also clears a stashed form if BlurHide raced form submission.
    let form_session = state.active_root_query().unwrap().0.session_id();
    state.push_form_view(
        PluginId::new("builtin.scripts"),
        StableCommandKey::new("builtin.scripts", "create"),
        "Create".into(),
        "Save".into(),
        vec![FormField {
            id: "name".into(),
            label: "Name".into(),
            kind: FormFieldKind::Text,
            value: "draft".into(),
            placeholder: String::new(),
            required: true,
        }],
    );
    state.handle_intent(UiIntent::BlurHide, SimInstant(1_000), WALL);
    state.clear_saved_state_for_session(form_session);
    assert!(state.show(None, SimInstant(1_300), WALL));
    assert!(state.active_root_query().is_some());
    assert_eq!(state.active_root_query().unwrap().1, "");
}

#[test]
fn hide_after_action_clears_stashed_form_and_root_query() {
    let mut state = launcher();
    state.push_form_view(
        PluginId::new("builtin.scripts"),
        StableCommandKey::new("builtin.scripts", "create"),
        "Create".into(),
        "Save".into(),
        vec![FormField {
            id: "name".into(),
            label: "Name".into(),
            kind: FormFieldKind::Text,
            value: "draft".into(),
            placeholder: String::new(),
            required: true,
        }],
    );
    state.hide_after_action(SimInstant(200));
    assert!(state.show(None, SimInstant(300), WALL));
    assert!(state.active_root_query().is_some());
    assert_eq!(state.active_root_query().unwrap().1, "");
}
