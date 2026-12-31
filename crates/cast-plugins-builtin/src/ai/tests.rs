use super::*;
use cast_platform::MockPlatformBackend;

fn configured(chat: bool) -> Ai {
    let backend = Arc::new(MockPlatformBackend::default());
    let mut config = AeroCastConfig::default_for_profile(backend.profile());
    config
        .plugin_overrides
        .entry(ID.into())
        .or_default()
        .preferences = BTreeMap::from([
        ("provider".into(), "ollama".into()),
        ("model".into(), "test-model".into()),
        ("chat".into(), chat.to_string()),
    ]);
    Ai {
        settings: Settings::load(&config),
        backend,
        session: Mutex::default(),
    }
}

#[test]
fn opt_in_and_endpoint_validation() {
    let backend = Arc::new(MockPlatformBackend::default());
    let mut config = AeroCastConfig::default_for_profile(backend.profile());
    assert!(plugin(&config, backend.clone()).root_items().is_empty());
    for (url, valid) in [
        ("http://example.org/", false),
        ("https://user:pass@example.org/", false),
        ("https://example.org/?key=plaintext", false),
        ("https://example.org/v1/chat/completions", true),
    ] {
        config
            .plugin_overrides
            .entry(ID.into())
            .or_default()
            .preferences = BTreeMap::from([
            ("provider".into(), "openai".into()),
            ("endpoint".into(), url.into()),
            ("model".into(), "test".into()),
        ]);
        assert_eq!(Settings::load(&config).is_ok(), valid);
    }
    config.plugin_overrides.get_mut(ID).unwrap().enabled = false;
    assert!(plugin(&config, backend).root_items().is_empty());
}

#[test]
fn typing_only_builds_rows_and_one_shot_keeps_no_history() {
    let ai = configured(false);
    assert!(!ai.search_on_empty());
    assert!(ai.search("hello", 1, &|| true).unwrap().is_empty());
    assert!(
        ai.search(&"x".repeat(MAX_PROMPT + 1), 1, &|| false)
            .is_err()
    );
    let rows = ai.search("hello", 10, &|| false).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].actions[0].id.0, "send");
    assert!(!rows[0].stable_key.as_str().contains("hello"));
    let payload = &rows[0].payload;
    for action in ["open", "follow", "unknown"] {
        assert!(
            ai.run(action, payload, &|| false, |_, _, _| panic!())
                .is_err()
        );
    }
    ai.run("send", payload, &|| false, |settings, body, _| {
        assert_eq!(
            settings.endpoint.as_str(),
            "http://127.0.0.1:11434/api/chat"
        );
        assert_eq!(body["messages"], json!([{"role":"user","content":"hello"}]));
        Ok("world".into())
    })
    .unwrap();
    assert!(ai.session.lock().unwrap().turns.is_empty());
}

#[test]
fn follow_up_is_explicit_and_lock_invalidates_inflight_response() {
    let ai = configured(true);
    let rows = |query: &str| ai.search(query, 10, &|| false).unwrap();
    assert!(ai.search_on_empty());
    let first = rows("first");
    ai.run("send", &first[0].payload, &|| false, |_, _, _| {
        Ok("one".into())
    })
    .unwrap();
    let history = rows("");
    assert!(
        matches!(ai.execute(&key(), "view", &history[0].payload, None),
        PluginActionOutcome::PushDetailWithActions { markdown, .. } if markdown.contains("one"))
    );
    let next = rows("second");
    assert_eq!(next[1].actions[0].id.0, "follow");
    assert!(
        ai.run("send", &next[0].payload, &|| false, |_, body, _| {
            assert_eq!(body["messages"].as_array().unwrap().len(), 1);
            Err("offline")
        })
        .is_err()
    );
    let result = ai.run("follow", &next[1].payload, &|| false, |_, body, stale| {
        assert_eq!(
            body["messages"],
            json!([
                {"role":"user","content":"first"}, {"role":"assistant","content":"one"},
                {"role":"user","content":"second"}
            ])
        );
        ai.clear_session();
        assert!(stale());
        Ok("late".into())
    });
    assert!(result.is_err());
    assert!(rows("").is_empty());
    assert!(
        ai.run("send", &next[0].payload, &|| false, |_, _, _| panic!())
            .is_err()
    );
}

#[test]
fn copy_actions_are_local_and_expire_with_the_session() {
    for chat in [false, true] {
        let ai = configured(chat);
        let draft = ai.search("hello", 1, &|| false).unwrap().remove(0);
        let copy = |action, payload: &BTreeMap<String, String>| {
            ai.run(action, payload, &|| false, |_, _, _| {
                panic!("unexpected submission")
            })
        };
        assert!(matches!(copy("copy-prompt", &draft.payload),
            Ok(PluginActionOutcome::CopyToClipboard { text, .. }) if text == "hello"));
        let PluginActionOutcome::PushDetailWithActions { payload, .. } = ai
            .run("send", &draft.payload, &|| false, |_, _, _| {
                Ok("world".into())
            })
            .unwrap()
        else {
            panic!("missing response actions")
        };
        assert_eq!(payload.contains_key("answer"), !chat);
        for (action, expected) in [("copy-prompt", "hello"), ("copy-response", "world")] {
            assert!(matches!(copy(action, &payload),
                Ok(PluginActionOutcome::CopyToClipboard { text, .. }) if text == expected));
        }
        ai.clear_session();
        assert!(copy("copy-response", &payload).is_err());
    }
}

#[test]
fn locked_session_search_clears_turns_and_cancels_inflight() {
    let backend = Arc::new(MockPlatformBackend::default());
    let mut config = AeroCastConfig::default_for_profile(backend.profile());
    config
        .plugin_overrides
        .entry(ID.into())
        .or_default()
        .preferences = BTreeMap::from([
        ("provider".into(), "ollama".into()),
        ("model".into(), "test-model".into()),
        ("chat".into(), "true".into()),
    ]);
    let ai = Ai {
        settings: Settings::load(&config),
        backend: backend.clone(),
        session: Mutex::default(),
    };
    let first = ai.search("secret question", 10, &|| false).unwrap();
    ai.run("send", &first[0].payload, &|| false, |_, _, _| {
        Ok("secret answer".into())
    })
    .unwrap();
    assert_eq!(ai.session.lock().unwrap().turns.len(), 1);

    // Locking the session causes search() to return empty and wipe turns.
    *backend.locked.lock().unwrap() = true;
    assert!(ai.search("", 10, &|| false).unwrap().is_empty());
    assert!(ai.search("more", 10, &|| false).unwrap().is_empty());
    assert!(ai.session.lock().unwrap().turns.is_empty());

    // Unlock and start a new request; locking mid-flight trips the stale closure.
    *backend.locked.lock().unwrap() = false;
    let next = ai.search("in-flight", 10, &|| false).unwrap();
    let res = ai.run("send", &next[0].payload, &|| false, |_, _, stale| {
        assert!(!stale());
        *backend.locked.lock().unwrap() = true;
        assert!(stale());
        Ok("late answer".into())
    });
    assert!(res.is_err());
    assert!(ai.session.lock().unwrap().turns.is_empty());
}
