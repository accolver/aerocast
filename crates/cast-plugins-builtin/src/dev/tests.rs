use super::*;
use cast_platform::{ClipboardCapture, ClipboardSensitivity, MockPlatformBackend, OsProfile};

fn dev() -> Box<dyn BuiltinPlugin> {
    plugin(
        &AeroCastConfig::default_for_profile(OsProfile::Macos),
        Arc::new(MockPlatformBackend::default()),
    )
}

#[test]
fn formatting_preserves_literals_and_duplicate_keys() {
    let raw = r#"{"z":[1.200e+02,{}],"a":"x,\"y","a":null}"#;
    let expected = r#"{
  "z": [
    1.200e+02,
    {}
  ],
  "a": "x,\"y",
  "a": null
}"#;
    assert_eq!(transform("format json", raw).unwrap(), expected);
    assert_eq!(transform("validate json", raw).unwrap(), "Valid JSON");
    assert!(transform("format json", "[1,]").is_err());
    assert!(transform("validate json", "{} {}").is_err());
}

#[test]
fn text_codecs_round_trip_without_form_semantics() {
    let input = "a +/é~*";
    assert_eq!(
        transform("url encode", input).unwrap(),
        "a%20%2B%2F%C3%A9~%2A"
    );
    assert_eq!(transform("url decode", "a+b").unwrap(), "a+b");
    for codec in ["url", "base64"] {
        let encoded = transform(&format!("{codec} encode"), input).unwrap();
        assert_eq!(
            transform(&format!("{codec} decode"), &encoded).unwrap(),
            input
        );
    }
    for bad in ["%", "%0Z", "%FF"] {
        assert!(transform("url decode", bad).is_err());
    }
    for bad in ["!", "/w=="] {
        assert!(transform("base64 decode", bad).is_err());
    }
    assert_eq!(
        dev()
            .inline_query("Base64 Encode Hi", SimWallTime(0))
            .unwrap()
            .copy_value,
        "SGk="
    );
}

#[test]
fn explains_and_validates_cron_fields() {
    assert_eq!(cron::explain("*/15 * * * *").unwrap(), "Every 15 minutes");
    assert_eq!(
        cron::explain("0 9 * * MON-FRI").unwrap(),
        "At 09:00 on Monday through Friday"
    );
    assert_eq!(
        cron::explain("0 9 * * MON-SUN").unwrap(),
        "At 09:00 on Monday through Sunday"
    );
    assert_eq!(
        cron::explain("0 9 * * FRI-SUN").unwrap(),
        "At 09:00 on Friday through Sunday"
    );
    assert_eq!(
        cron::explain("0 9 * * SAT-SUN").unwrap(),
        "At 09:00 on Saturday through Sunday"
    );
    assert_eq!(
        cron::explain("5/15 * * * *").unwrap(),
        "Every 15 minutes from 5 through 59"
    );
    let every_both = cron::explain("*/15 */2 * * *").unwrap();
    assert_eq!(every_both, "Every 15 minutes, every 2 hours");
    assert!(!every_both.contains("during hours every"));
    assert_eq!(
        cron::explain("30 12 1 JAN 0").unwrap(),
        "At 12:30 on day-of-month 1 or Sunday in January"
    );
    for invalid in [
        "1 2",
        "60 * * * *",
        "0 24 * * *",
        "*/0 * * * *",
        "0 0 0 * *",
        "0 0 * * 5-1",
        "0 0 * * */8",
    ] {
        assert!(cron::explain(invalid).is_none());
    }
}

#[test]
fn color_answers_and_picker_actions() {
    let p = dev();
    for (query, expected) in [
        ("#FF5733 to RGB", "rgb(255, 87, 51)"),
        ("#0f0 to hsl", "hsl(120, 100%, 50%)"),
        ("hsl(240, 100%, 50%) to HEX", "#0000FF"),
        ("rgb(255, 87, 51)", "#FF5733"),
    ] {
        assert_eq!(
            p.inline_query(query, SimWallTime(0)).unwrap().copy_value,
            expected
        );
    }
    for query in ["#éa", "rgb(256,0,0)", "hsl(NaN,1%,2%)", "1700000000"] {
        assert!(p.inline_query(query, SimWallTime(0)).is_none());
    }
    assert!(p.search_on_empty());
    assert_eq!(p.search("", 3, &|| false).unwrap().len(), 3);
    assert!(p.search("blue", 5, &|| true).unwrap().is_empty());
    let row = p.search("#ff5733", 1, &|| false).unwrap().remove(0);
    let inline = p.inline_query("#ff5733 to rgb", SimWallTime(0)).unwrap();
    assert_eq!(inline.action_values["copy-hex"], "#FF5733");
    assert!(inline.item.actions.iter().any(|a| a.id.0 == "copy-hex"));
    assert!(inline.item.actions.iter().all(|a| !a.id.0.contains("#FF5733")));
    assert!(matches!(
        p.execute(&row.stable_key, "paste", &row.payload, None),
        PluginActionOutcome::PasteToOrigin { text, .. } if text == "#FF5733"
    ));
    assert!(
        matches!(p.execute(&row.stable_key, "rgb", &row.payload, None),
        PluginActionOutcome::CopyToClipboard { text, .. } if text == "rgb(255, 87, 51)")
    );
}

#[test]
fn uuid_has_random_version_and_variant() {
    let first = uuid().unwrap();
    assert_ne!(first, uuid().unwrap());
    assert_eq!(
        first.split('-').map(str::len).collect::<Vec<_>>(),
        [8, 4, 4, 4, 12]
    );
    assert_eq!(&first[14..15], "4");
    assert!("89ab".contains(&first[19..20]));
}

#[test]
fn clipboard_transform_requires_eligible_text() {
    let backend = Arc::new(MockPlatformBackend::default());
    let mut config = AeroCastConfig::default_for_profile(OsProfile::Macos);
    config.clipboard.enabled = true;
    let p = plugin(&config, backend.clone());
    let run = || {
        p.execute(
            &StableCommandKey::new(ID, "base64-encode"),
            "run",
            &BTreeMap::new(),
            None,
        )
    };
    *backend.clipboard_capture.lock().unwrap() = Some(ClipboardCapture {
        text: "Hi".into(),
        source_app_id: Some("editor".into()),
        sensitivity: ClipboardSensitivity::Normal,
        echo_nonce: None,
    });
    assert!(
        matches!(run(), PluginActionOutcome::CopyToClipboard { text, concealed: true, .. } if text == "SGk=")
    );
    assert!(matches!(
        p.execute_cancellable(
            &StableCommandKey::new(ID, "base64-encode"),
            "run",
            &BTreeMap::new(),
            None,
            &|| true
        ),
        PluginActionOutcome::Error(_)
    ));
    *backend.locked.lock().unwrap() = true;
    assert!(matches!(run(), PluginActionOutcome::Error(_)));
    *backend.locked.lock().unwrap() = false;
    backend
        .clipboard_capture
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .sensitivity = ClipboardSensitivity::Concealed;
    assert!(matches!(run(), PluginActionOutcome::Error(_)));
}

#[test]
fn color_picker_opens_grid_and_pick_color_records_recent_history() {
    let backend = Arc::new(MockPlatformBackend::default());
    let config = AeroCastConfig::default_for_profile(OsProfile::Macos);
    let p = plugin(&config, backend.clone());

    let pick_key = StableCommandKey::new(ID, "pick-color");
    let picker_key = StableCommandKey::new(ID, "color-picker");
    let root_items = p.root_items();
    let pick_entry = root_items
        .iter()
        .find(|item| item.stable_key == pick_key)
        .expect("pick-color command");
    assert_eq!(pick_entry.title, "Pick Color from Screen");
    assert!(pick_entry.keywords.iter().any(|k| k == "eyedropper"));
    assert!(p.dismiss_before_execute(&pick_key, "pick", &BTreeMap::new()));
    assert!(!p.dismiss_before_execute(&picker_key, "search", &BTreeMap::new()));

    // Color picker pushes a 5-column grid (and does not bypass via search_placeholder).
    assert!(p.search_placeholder(&picker_key, "search").is_none());
    assert_eq!(
        p.execute(&picker_key, "search", &BTreeMap::new(), None),
        PluginActionOutcome::PushGrid {
            placeholder: COLOR_GRID_PLACEHOLDER.into(),
            columns: 5,
        }
    );

    // Pick two colors, then re-pick the first to verify deduplication & recency ordering.
    for (raw, expected) in [
        ("#12ab34", "#12AB34"),
        ("#ff5733", "#FF5733"),
        ("#12AB34", "#12AB34"),
    ] {
        *backend.picked_color.lock().unwrap() = Some(raw.into());
        assert_eq!(
            p.execute(&pick_key, "pick", &BTreeMap::new(), None),
            PluginActionOutcome::CopyToClipboard {
                text: expected.into(),
                concealed: false,
                hud: Some(format!("Picked {expected}")),
                hide_overlay: true,
            }
        );
    }

    let swatches = p.search("", 5, &|| false).unwrap();
    assert_eq!(swatches[0].payload.get("hex").map(String::as_str), Some("#12AB34"));
    assert_eq!(swatches[1].payload.get("hex").map(String::as_str), Some("#FF5733"));
    assert!(swatches[0].title.contains("Recent"));

    // Invalid hex values from backend are rejected without mutating history.
    for bad in ["#FFF", "rgb(0,0,0)", "#GGGGGG", ""] {
        *backend.picked_color.lock().unwrap() = Some(bad.into());
        assert!(matches!(
            p.execute(&pick_key, "pick", &BTreeMap::new(), None),
            PluginActionOutcome::Error(_)
        ));
    }

    // Cap recent history at 24 unique entries.
    for i in 0..26u8 {
        *backend.picked_color.lock().unwrap() = Some(format!("#{i:02x}1020"));
        assert!(matches!(
            p.execute(&pick_key, "pick", &BTreeMap::new(), None),
            PluginActionOutcome::CopyToClipboard { .. }
        ));
    }
    let recent_rows = p.search("recent", 50, &|| false).unwrap();
    assert_eq!(recent_rows.len(), 24);
    assert_eq!(
        recent_rows[0].payload.get("hex").map(String::as_str),
        Some("#191020")
    );

    // clear_session clears recent history.
    p.clear_session();
    assert!(p.search("recent", 10, &|| false).unwrap().is_empty());

    // Session lock & cancellation reject eyedropper execution.
    *backend.picked_color.lock().unwrap() = Some("#ABCDEF".into());
    assert!(matches!(
        p.execute_cancellable(&pick_key, "pick", &BTreeMap::new(), None, &|| true),
        PluginActionOutcome::Error(_)
    ));
    *backend.locked.lock().unwrap() = true;
    assert!(matches!(
        p.execute(&pick_key, "pick", &BTreeMap::new(), None),
        PluginActionOutcome::Error(_)
    ));
    *backend.locked.lock().unwrap() = false;
    assert!(p.search("recent", 10, &|| false).unwrap().is_empty());
}
