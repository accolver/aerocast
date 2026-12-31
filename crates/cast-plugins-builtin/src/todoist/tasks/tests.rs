use super::*;

fn snapshot() -> Snapshot {
    let page: Page = serde_json::from_value(json!({"results":[
        {"id":"abc123","content":"Call Sam","description":"Private details","due":{"date":"2026-12-29"},"labels":["work"]},
        {"id":"xyz","content":"Call Sam","due":null,"labels":["home"]},
        {"id":"last","content":"Buy milk","due":null,"labels":["home"]}
    ]}))
    .unwrap();
    Snapshot::new(page.results)
}

fn no_send(_: &str, _: Value, _: &dyn Fn() -> bool) -> Result<(), &'static str> {
    panic!("unexpected Todoist write")
}

fn choose(tasks: &Tasks, row: &CatalogEntry, action: &str) -> PluginActionOutcome {
    tasks.action(&row.stable_key, action, &row.payload, &|| false, no_send)
}

#[test]
fn preview_keeps_description_out_of_results_and_checks_snapshot() {
    let tasks = Tasks(Mutex::new(snapshot()));
    let row = &tasks.search("", 10, &|| false).unwrap()[0];
    assert!(!row.subtitle.as_deref().unwrap().contains("Private details"));
    assert!(matches!(choose(&tasks, row, "preview"),
        PluginActionOutcome::PushDetailWithActions { markdown, metadata, actions, .. }
        if markdown.contains("Private details") && metadata.len() == 2
            && actions.iter().any(|a| a.id.0 == "complete" && a.destructive)));
    tasks.clear();
    assert!(matches!(
        choose(&tasks, row, "preview"),
        PluginActionOutcome::Error(_)
    ));
}

#[test]
fn complete_requires_confirmation_and_only_closes_the_selected_id() {
    let tasks = Tasks(Mutex::new(snapshot()));
    let rows = tasks.search("SAM", 10, &|| false).unwrap();
    assert_eq!(rows.len(), 2);
    assert_ne!(rows[0].stable_key, rows[1].stable_key);
    assert_eq!(rows[0].subtitle.as_deref(), Some("2026-12-29 · @work"));
    let row = &rows[1];
    assert_eq!(row.actions[0].id.0, "open");
    assert!(
        row.actions
            .iter()
            .any(|a| a.id.0 == "complete" && a.destructive)
    );
    assert!(
        matches!(choose(&tasks, row, "open"), PluginActionOutcome::OpenTarget { target, .. }
        if target == "https://app.todoist.com/app/task/xyz")
    );
    let result = tasks.action(
        &row.stable_key,
        "complete",
        &row.payload,
        &|| false,
        |url, body, _| {
            assert_eq!(url, "https://api.todoist.com/api/v1/tasks/xyz/close");
            assert_eq!(body, json!({}));
            Ok(())
        },
    );
    assert!(matches!(
        result,
        PluginActionOutcome::Done {
            hide_overlay: true,
            ..
        }
    ));
    assert!(matches!(
        choose(&tasks, row, "complete"),
        PluginActionOutcome::Error(_)
    ));
}

#[test]
fn reschedule_validates_dates_and_never_uses_last_selected_task() {
    let tasks = Tasks(Mutex::new(snapshot()));
    let rows = tasks.search("", 10, &|| false).unwrap();
    for row in &rows {
        let PluginActionOutcome::PushForm { fields, .. } = choose(&tasks, row, "reschedule") else {
            panic!("expected reschedule form")
        };
        assert!(matches!(fields[0].kind, FormFieldKind::DatePicker));
        assert!(fields[0].required);
    }
    let key = &rows[0].stable_key;
    let date = |s: &str| BTreeMap::from([("date".into(), s.into())]);
    assert!(
        matches!(tasks.reschedule(key, &date("2027-02-29"), &|| false, no_send),
        PluginActionOutcome::FormValidationErrors(errors) if errors.contains_key("date"))
    );
    assert!(matches!(
        tasks.reschedule(key, &date("2027-03-01"), &|| true, no_send),
        PluginActionOutcome::Error(_)
    ));
    let result = tasks.reschedule(key, &date("2027-03-01"), &|| false, |url, body, _| {
        assert_eq!(url, "https://api.todoist.com/api/v1/tasks/abc123");
        assert_eq!(body, json!({"due_date":"2027-03-01"}));
        Ok(())
    });
    assert!(matches!(
        result,
        PluginActionOutcome::Done {
            hide_overlay: true,
            ..
        }
    ));
}

#[test]
fn failed_reschedule_keeps_the_form_retryable_and_does_not_retarget() {
    let tasks = Tasks(Mutex::new(snapshot()));
    let row = &tasks.search("milk", 10, &|| false).unwrap()[0];
    let values = BTreeMap::from([("date".into(), "2027-03-04".into())]);
    let result = tasks.reschedule(&row.stable_key, &values, &|| false, |url, _, cancelled| {
        assert!(!cancelled());
        assert_eq!(url, "https://api.todoist.com/api/v1/tasks/last");
        Err("Offline")
    });
    assert!(
        matches!(result, PluginActionOutcome::FormValidationErrors(errors) if errors["date"] == "Offline")
    );
    assert!(
        matches!(choose(&tasks, row, "open"), PluginActionOutcome::OpenTarget { target, .. }
        if target.ends_with("/last"))
    );
}

#[test]
fn rejects_swapped_payloads_and_stale_rows_or_forms_even_after_same_ids_reload() {
    let tasks = Tasks(Mutex::new(snapshot()));
    let mut rows = tasks.search("", 10, &|| false).unwrap();
    let row = rows.remove(0);
    assert!(matches!(
        tasks.action(
            &row.stable_key,
            "complete",
            &rows[0].payload,
            &|| false,
            no_send
        ),
        PluginActionOutcome::Error(_)
    ));
    let date = BTreeMap::from([("date".into(), "2027-01-01".into())]);
    tasks.clear();
    *tasks.0.lock().unwrap() = snapshot();
    for action in ["open", "complete", "reschedule", "label-0"] {
        assert!(matches!(
            choose(&tasks, &row, action),
            PluginActionOutcome::Error(_)
        ));
    }
    assert!(matches!(
        tasks.reschedule(&row.stable_key, &date, &|| false, no_send),
        PluginActionOutcome::Error(_)
    ));
}

#[test]
fn label_actions_filter_locally_combine_with_title_and_reset() {
    let tasks = Tasks(Mutex::new(snapshot()));
    let row = &tasks.search("@WORK", 10, &|| false).unwrap()[0];
    let PluginActionOutcome::PushDetailWithActions { actions, .. } = choose(&tasks, row, "labels")
    else {
        panic!("expected label actions")
    };
    assert_eq!(actions.len(), 3);
    let home = actions
        .iter()
        .find(|a| a.title == "Filter by @home")
        .unwrap();
    assert!(matches!(
        choose(&tasks, row, &home.id.0),
        PluginActionOutcome::Done {
            hide_overlay: false,
            ..
        }
    ));
    assert_eq!(tasks.search("", 10, &|| false).unwrap().len(), 2);
    let filtered = tasks.search("Sam", 10, &|| false).unwrap();
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].payload["task"], "xyz");
    assert!(matches!(
        choose(&tasks, &filtered[0], "all-labels"),
        PluginActionOutcome::Done { .. }
    ));
    assert_eq!(tasks.search("", 10, &|| false).unwrap().len(), 3);
}
