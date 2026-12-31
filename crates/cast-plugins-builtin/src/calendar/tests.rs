use super::*;

#[test]
fn calendar_home_limits_to_verified_calls_and_search_merges_sources() {
    let (_dir, calendar) = fixture(
        "BEGIN:VEVENT\nSUMMARY:Local review\nDTSTART:20260301T133300Z\nDTEND:20260301T140000Z\nEND:VEVENT",
    );
    let mut events = ConnectedEvents::default();
    let now: Timestamp = "2026-03-01T13:30:00Z".parse().unwrap();
    let at = |minutes: i64| {
        now.checked_add(minutes.minutes())
            .unwrap()
            .to_zoned(TimeZone::UTC)
    };
    for (name, minutes, url) in [
        ("Earlier", -5, "https://zoom.us/j/123"),
        (
            "Fake",
            1,
            "https://meet.google.com.evil.example/abc-defg-hij",
        ),
        ("Design review", 15, "https://meet.google.com/abc-defg-hij"),
        ("Later", 16, "https://teams.microsoft.com/meet/123"),
    ] {
        events.add(
            name.into(),
            (at(minutes), at(40)),
            false,
            "Room 7".into(),
            String::new(),
            vec![url.into()],
        );
    }
    let search = |query, home| {
        calendar
            .agenda_with(query, 10, &|| false, now, TimeZone::UTC, &events, home)
            .unwrap()
    };
    let home = search("", true);
    assert_eq!(
        home.iter().map(|r| r.title.as_str()).collect::<Vec<_>>(),
        ["Design review", "Earlier"]
    );
    assert_eq!(home[0].actions[0].id.0, "join");
    assert_eq!(search("review", false).len(), 2);
    assert_eq!(
        search("room design", false)[0].payload["meeting"],
        "https://meet.google.com/abc-defg-hij"
    );
    assert_eq!(search("fake", false)[0].actions[0].id.0, "detail");
}

#[test]
fn audit_all_day_label() {
    assert_eq!(parse_event_time_field(" All Day "), Ok(None));
}

#[cfg(unix)]
#[test]
fn audit_default_calendar() {
    if std::env::var_os("CAST_TEST_CAL_HOME").is_none() {
        let home = tempfile::tempdir().unwrap();
        assert!(
            Command::new(std::env::current_exe().unwrap())
                .env("HOME", home.path())
                .env("CAST_TEST_CAL_HOME", home.path())
                .args(["--exact", "calendar::tests::audit_default_calendar"])
                .status()
                .unwrap()
                .success()
        );
        return;
    }
    let (_, mut calendar) = fixture("");
    calendar.sources.clear();
    let path = calendar.target_write_path().unwrap();
    assert!(path.starts_with(std::env::var_os("CAST_TEST_CAL_HOME").unwrap()));
    write_calendar_atomic(&path, "BEGIN:VCALENDAR\nBEGIN:VEVENT\nSUMMARY:Default\nDTSTART:20260302T120000Z\nEND:VEVENT\nEND:VCALENDAR\n").unwrap();
    assert_eq!(rows(&calendar, "Default", 10).len(), 1);
}

#[test]
fn audit_calendar_manifest() {
    let (_dir, mut calendar) = fixture("");
    calendar
        .feeds
        .push("https://calendar.example.com/a.ics".into());
    let caps = calendar.manifest().capabilities;
    assert!(caps.exec_binaries.contains(&"curl".into()));
    assert_eq!(caps.filesystem_write, caps.filesystem_read);
}

fn fixture(events: &str) -> (tempfile::TempDir, Calendar) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("agenda.ics");
    std::fs::write(&path, format!("BEGIN:VCALENDAR\n{events}\nEND:VCALENDAR\n")).unwrap();
    (
        dir,
        Calendar {
            display: DisplayOptions::default(),
            sources: vec![path],
            feeds: vec![],
            eventkit: EventKitMode::Off,
            days: 30,
            backend: Arc::new(cast_platform::MockPlatformBackend::default()),
            cache: Mutex::default(),
            feed_cache: Mutex::default(),
            eventkit_cache: Mutex::default(),
        },
    )
}

fn rows(calendar: &Calendar, query: &str, limit: usize) -> Vec<CatalogEntry> {
    calendar
        .agenda(
            query,
            limit,
            &|| false,
            "2026-03-01T13:30:00Z".parse().unwrap(),
            TimeZone::UTC,
        )
        .unwrap()
}

#[test]
fn explicit_meeting_browser_requires_a_unique_installed_app() {
    let backend = Arc::new(cast_platform::MockPlatformBackend::with_apps(vec![
        InstalledApp {
            app_id: "org.mozilla.firefox".into(),
            name: "Firefox".into(),
            path: "/mock/firefox".into(),
            keywords: vec![],
        },
    ]));
    let mut config = AeroCastConfig::default_for_profile(backend.profile());
    config
        .plugin_overrides
        .entry(ID.into())
        .or_default()
        .preferences
        .insert("browser".into(), "Firefox".into());
    let mut calendar = configured(&config, backend.clone());
    let payload = BTreeMap::from([(
        "meeting".into(),
        "https://meet.google.com/abc-defg-hij".into(),
    )]);
    let join =
        |calendar: &Calendar| calendar.execute(&command().stable_key, "join", &payload, None);
    assert!(matches!(join(&calendar), PluginActionOutcome::Done { .. }));
    calendar.display.browser = Some("Unknown".into());
    assert!(matches!(join(&calendar), PluginActionOutcome::Error(_)));
    assert_eq!(backend.opened_with.lock().unwrap().len(), 1);
    assert!(backend.opened.lock().unwrap().is_empty());
}

#[test]
fn schedule_filters_before_limit_and_confirms_the_verified_host() {
    let (_dir, mut calendar) = fixture(concat!(
        "BEGIN:VEVENT\nDTSTART:20260301T130000Z\nDTEND:20260301T140000Z\nSUMMARY:In progress\nEND:VEVENT\n",
        "BEGIN:VEVENT\nDTSTART:20260301T133500Z\nSUMMARY:No link\nEND:VEVENT\n",
        "BEGIN:VEVENT\nDTSTART:20260301T134500Z\nSUMMARY:Call\nLOCATION:https://meet.google.com/abc-defg-hij\nEND:VEVENT",
    ));
    calendar.display.hide_ongoing = true;
    assert_eq!(rows(&calendar, "", 1)[0].title, "No link");
    calendar.display.meetings_only = true;
    calendar.display.confirm_join = true;
    let row = rows(&calendar, "", 1).pop().unwrap();
    assert_eq!(row.title, "Call");
    let PluginActionOutcome::PushDetailWithActions {
        markdown,
        actions,
        payload,
        ..
    } = calendar.execute(&row.stable_key, "join", &row.payload, None)
    else {
        panic!("expected confirmation")
    };
    assert!(markdown.contains("meet.google.com"));
    assert!(
        matches!(calendar.execute(&row.stable_key, &actions[0].id.0, &payload, None),
        PluginActionOutcome::OpenTarget { target, .. } if target == "https://meet.google.com/abc-defg-hij")
    );
}

#[test]
fn calendar_joins_folded_link_and_revalidates_payload() {
    let (_dir, calendar) = fixture(
        "BEGIN:VEVENT\r\nDTSTART:20260301T133000Z\r\nSUMMARY:Design\\, Review\r\nDESCRIPTION:Join https://meet.google.com/abc-\r\n defg-hij\r\nEND:VEVENT",
    );
    let row = rows(&calendar, "review design", 10).pop().unwrap();
    assert_eq!(row.title, "Design, Review");
    assert_eq!(row.actions[0].shortcut.as_deref(), Some("Enter"));
    assert!(
        matches!(calendar.execute(&row.stable_key,&row.actions[0].id.0,&row.payload,None),
        PluginActionOutcome::OpenTarget { target, .. } if target == "https://meet.google.com/abc-defg-hij")
    );
    for url in [
        "http://zoom.us/j/123",
        "https://zoom.us.example.org/j/123",
        "https://example.org@zoom.us/j/123",
        "https://zoom.us:444/j/123",
        "https://zoom.us/redirect",
        "file:///tmp/a",
        "javascript:alert(1)",
        "https://zoom.us/j/123\n",
    ] {
        let payload = BTreeMap::from([("meeting".into(), url.into())]);
        assert!(
            matches!(
                calendar.execute(&row.stable_key, "join", &payload, None),
                PluginActionOutcome::Error(_)
            ),
            "{url}"
        );
    }
    assert!(meeting("https://us02web.zoom.us/j/123456789?pwd=abc").is_some());
    assert!(meeting("https://teams.microsoft.com/l/meetup-join/19%3ameeting_abc/0").is_some());
}

#[test]
fn calendar_expanded_conference_links_accept_valid_and_reject_invalid() {
    for valid in [
        "https://zoom.us/j/987654321",
        "https://us06web.zoom.com/my/standup",
        "https://meet.google.com/abc-defg-hij",
        "https://teams.microsoft.com/l/meetup-join/19%3ameeting_xyz/0",
        "https://teams.live.com/meet/93847291",
        "https://acme.webex.com/meet/jdoe",
        "https://acme.webex.com/join/room123",
        "https://meet.jit.si/AeroCastWeekly",
        "https://whereby.com/aerocast-design",
        "https://app.slack.com/huddle/T12345/C67890",
        "https://discord.gg/aerocast",
        "https://discord.com/channels/123456789/987654321",
        "https://facetime.apple.com/join#v=1&p=abc&k=def",
    ] {
        assert!(
            meeting(valid).is_some(),
            "expected valid meeting URL: {valid}"
        );
    }

    for invalid in [
        "https://whereby.com/",
        "https://whereby.com/a/b",
        "https://app.slack.com/client/T123/C456",
        "https://app.slack.com/huddle/",
        "https://discord.gg/",
        "https://discord.com/login",
        "https://discord.com/channels/",
        "https://facetime.apple.com/",
        "https://facetime.apple.com/other",
        "https://evil-whereby.com/room",
        "http://meet.jit.si/Room",
    ] {
        assert!(
            meeting(invalid).is_none(),
            "expected invalid meeting URL to be rejected: {invalid}"
        );
    }
}

#[test]
fn calendar_relative_time_badges() {
    let now: Timestamp = "2026-03-01T13:30:00Z".parse().unwrap();
    let (_dir, calendar) = fixture(
        "BEGIN:VEVENT
DTSTART:20260301T131500Z
DURATION:PT30M
SUMMARY:Ongoing
END:VEVENT
BEGIN:VEVENT
DTSTART:20260301T134200Z
DURATION:PT30M
SUMMARY:Soon
END:VEVENT
BEGIN:VEVENT
DTSTART:20260301T153000Z
DURATION:PT30M
SUMMARY:LaterToday
END:VEVENT
BEGIN:VEVENT
DTSTART:20260302T100000Z
DURATION:PT30M
SUMMARY:NextDay
END:VEVENT
BEGIN:VEVENT
DTSTART:20260305T100000Z
DURATION:PT30M
SUMMARY:NextWeek
END:VEVENT",
    );

    let results = calendar
        .agenda("", 10, &|| false, now, TimeZone::UTC)
        .unwrap();
    assert_eq!(results.len(), 5);
    assert_eq!(results[0].category, "Now");
    assert!(results[0].subtitle.as_ref().unwrap().starts_with("Now · "));
    assert_eq!(results[1].category, "In 12m");
    assert!(
        results[1]
            .subtitle
            .as_ref()
            .unwrap()
            .starts_with("In 12m · ")
    );
    assert_eq!(results[2].category, "In 2h");
    assert!(
        results[2]
            .subtitle
            .as_ref()
            .unwrap()
            .starts_with("In 2h · ")
    );
    assert_eq!(results[3].category, "Tomorrow");
    assert!(
        results[3]
            .subtitle
            .as_ref()
            .unwrap()
            .starts_with("Tomorrow · ")
    );
    assert_eq!(results[4].category, "In 4d");
}

#[test]
fn google_drafts_encode_fields_and_cross_midnight_with_exclusive_end() {
    let mut form = ValidatedEventForm {
        title: "R&D + Review",
        attendees: vec!["a+b@example.com"],
        date: Date::constant(2026, 12, 31),
        time: Some(Time::constant(23, 45, 0, 0)),
        duration_mins: 30,
        notes: "one\ntwo #3",
        location: "Room A & B",
    };
    let params = |form: &ValidatedEventForm<'_>| {
        Url::parse(&google_event_url(form, TimeZone::UTC).unwrap())
            .unwrap()
            .query_pairs()
            .into_owned()
            .collect::<BTreeMap<_, _>>()
    };
    let q = params(&form);
    assert_eq!(q["dates"], "20261231T234500Z/20270101T001500Z");
    assert_eq!(q["text"], form.title);
    assert_eq!(q["add"], "a+b@example.com");
    assert_eq!(q["location"], form.location);
    assert_eq!(q["details"], form.notes);
    form.time = None;
    assert_eq!(params(&form)["dates"], "20261231/20270101");
}

#[test]
fn calendar_create_event_push_form_and_submit_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("my-schedule.ics");
    let backend = Arc::new(cast_platform::MockPlatformBackend::default());
    let mut cfg = AeroCastConfig::default_for_profile(backend.profile());
    cfg.calendar.sources = vec![path.display().to_string()];
    cfg.calendar.eventkit = "off".into();

    let cal = Calendar {
        display: DisplayOptions::default(),
        sources: vec![path.clone()],
        feeds: vec![],
        eventkit: EventKitMode::Off,
        days: 30,
        backend: backend.clone(),
        cache: Mutex::default(),
        feed_cache: Mutex::default(),
        eventkit_cache: Mutex::default(),
    };

    let create_key = StableCommandKey::new(ID, "create");
    let form = cal.execute(&create_key, "create", &BTreeMap::new(), None);
    let PluginActionOutcome::PushForm { title, fields, .. } = form else {
        panic!("expected PushForm for builtin.calendar:create");
    };
    assert_eq!(title, CREATE_TITLE);
    let field_ids: Vec<&str> = fields.iter().map(|f| f.id.as_str()).collect();
    assert_eq!(
        field_ids,
        vec![
            "title",
            "destination",
            "date",
            "time",
            "duration",
            "attendees",
            "location",
            "notes"
        ]
    );
    assert_eq!(fields[2].kind, FormFieldKind::DatePicker);
    assert_eq!(fields[2].value.len(), 10);
    assert!(Date::strptime("%Y-%m-%d", &fields[2].value).is_ok());
    assert_eq!(fields[3].kind, FormFieldKind::TimePicker);
    assert!(fields[3].value.ends_with(" AM") || fields[3].value.ends_with(" PM"));
    let default_time = parse_event_time_field(&fields[3].value).unwrap().unwrap();
    assert!(matches!(default_time.minute(), 0 | 30));
    assert_eq!(fields[4].value, "30");

    // Validation failures return per-field FormValidationErrors and do not create the file.
    for (bad_date, bad_time, bad_dur, expected_key) in [
        ("2026-13-40", "09:30", "30", "date"),
        ("2026-12-233", "09:30", "30", "date"),
        ("2026-03-05", "25:99", "30", "time"),
        ("2026-03-05", "39999999", "30", "time"),
        ("2026-03-05", "09:30", "0", "duration"),
        ("2026-03-05", "09:30", "not-a-number", "duration"),
    ] {
        let bad = BTreeMap::from([
            ("title".into(), "Broken".into()),
            ("date".into(), bad_date.into()),
            ("time".into(), bad_time.into()),
            ("duration".into(), bad_dur.into()),
        ]);
        let outcome = cal.submit_form(&create_key, &bad, &|| false);
        assert!(
            matches!(
                outcome,
                PluginActionOutcome::FormValidationErrors(ref errors)
                    if errors.len() == 1 && errors.contains_key(expected_key)
            ),
            "expected FormValidationErrors with key '{expected_key}', got {outcome:?}"
        );
    }

    // Multiple invalid fields are reported together in FormValidationErrors.
    let all_bad = BTreeMap::from([
        ("title".into(), "   ".into()),
        ("date".into(), "2026-12-233".into()),
        ("time".into(), "39999999".into()),
        ("duration".into(), "2000".into()),
        ("attendees".into(), "guest@example.org\r\nSUMMARY:Injected".into()),
        ("location".into(), "Room\x07A".into()),
        ("notes".into(), "Agenda\x00note".into()),
    ]);
    let multi_outcome = cal.submit_form(&create_key, &all_bad, &|| false);
    assert!(matches!(
        multi_outcome,
        PluginActionOutcome::FormValidationErrors(ref errors)
            if errors.contains_key("title")
                && errors.contains_key("date")
                && errors.contains_key("time")
                && errors.contains_key("duration")
                && errors.contains_key("attendees")
                && errors.contains_key("location")
                && errors.contains_key("notes")
    ));
    assert!(!path.exists());

    // Valid event creates the ICS file with proper escaping & folding and parses back cleanly.
    let values = BTreeMap::from([
        ("title".into(), "Architecture, Sync; Q2".into()),
        ("attendees".into(), "guest@example.org, GUEST@example.org".into()),
        ("date".into(), "2026-03-05".into()),
        ("time".into(), "09:30".into()),
        ("duration".into(), "45".into()),
        ("location".into(), "https://whereby.com/aerocast-arch".into()),
        (
            "notes".into(),
            "Line 1\nLine 2 with a very long agenda description that exceeds seventy-five octets to exercise RFC 5545 folding".into(),
        ),
    ]);
    let outcome = cal.submit_form(&create_key, &values, &|| false);
    assert!(matches!(
        outcome,
        PluginActionOutcome::Done {
            hide_overlay: false,
            hud: Some(ref msg),
            toast: None,
        } if msg == "Event created"
    ));

    let raw = std::fs::read_to_string(&path).unwrap();
    assert_eq!(raw.matches("ATTENDEE:mailto:").count(), 1);
    assert!(raw.contains("ATTENDEE:mailto:guest@example.org\r\n"));
    assert!(raw.contains("BEGIN:VCALENDAR\r\n"));
    assert!(raw.contains("BEGIN:VEVENT\r\n"));
    assert!(raw.contains("UID:"));
    assert!(raw.contains("SUMMARY:Architecture\\, Sync\\; Q2\r\n"));
    assert!(raw.contains("\r\n "));
    assert!(raw.contains("END:VCALENDAR\r\n"));

    let listed = rows(&cal, "Architecture", 10);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].title, "Architecture, Sync; Q2");
    assert!(
        listed[0]
            .subtitle
            .as_ref()
            .unwrap()
            .contains("03-05 09:30–10:15")
    );
    assert_eq!(
        listed[0].payload.get("meeting").map(String::as_str),
        Some("https://whereby.com/aerocast-arch")
    );

    // Appending a second event preserves the first event.
    let second = BTreeMap::from([
        ("title".into(), "Follow-up".into()),
        ("date".into(), "2026-03-06".into()),
        ("time".into(), "14:00".into()),
        ("duration".into(), "60".into()),
    ]);
    assert!(matches!(
        cal.submit_form(&create_key, &second, &|| false),
        PluginActionOutcome::Done { .. }
    ));
    let all = rows(&cal, "", 10);
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].title, "Architecture, Sync; Q2");
    assert_eq!(all[1].title, "Follow-up");

    // Session lock blocks form submission.
    *backend.locked.lock().unwrap() = true;
    assert!(matches!(
        cal.submit_form(&create_key, &second, &|| false),
        PluginActionOutcome::Error(msg) if msg == "Session locked"
    ));
}

#[test]
fn calendar_merges_config_and_legacy_sources_and_validates_feeds() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.ics");
    let b = dir.path().join("b.ics");
    std::fs::write(
        &a,
        "BEGIN:VCALENDAR\nBEGIN:VEVENT\nDTSTART:20260302T090000Z\nSUMMARY:FromConfig\nEND:VEVENT\nEND:VCALENDAR\n",
    )
    .unwrap();
    std::fs::write(
        &b,
        "BEGIN:VCALENDAR\nBEGIN:VEVENT\nDTSTART:20260302T100000Z\nSUMMARY:FromLegacy\nEND:VEVENT\nEND:VCALENDAR\n",
    )
    .unwrap();

    let backend = Arc::new(cast_platform::MockPlatformBackend::default());
    let mut cfg = AeroCastConfig::default_for_profile(backend.profile());
    cfg.calendar.sources = vec![a.display().to_string()];
    cfg.calendar.eventkit = "off".into();
    cfg.plugin_overrides
        .entry(ID.into())
        .or_default()
        .preferences
        .insert(
            "sources".into(),
            format!("{}\n{}", a.display(), b.display()),
        );
    let provider = plugin(&cfg, backend);
    // Deduped to 2 sources total.
    assert_eq!(provider.manifest().capabilities.filesystem_read.len(), 2);
    assert_eq!(provider.root_items().len(), 2);

    assert!(validate_feed_url("https://calendar.example.com/team.ics").is_ok());
    assert!(validate_feed_url("http://calendar.example.com/team.ics").is_err());
    assert!(validate_feed_url("https://user:pass@calendar.example.com/team.ics").is_err());
    assert!(validate_feed_url("https://calendar.example.com/team.ics\n").is_err());

    let ek_json = r#"[{"title":"Design Crit","start":1772372400000,"end":1772376000000,"all_day":false,"location":"https://discord.gg/aerocast","description":""}]"#;
    let parsed = parse_eventkit_json(ek_json, &TimeZone::UTC).unwrap();
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].title, "Design Crit");
    assert_eq!(
        parsed[0].link.as_ref().map(Url::as_str),
        Some("https://discord.gg/aerocast")
    );
}

#[test]
fn calendar_weekly_dst_exceptions_and_moved_events() {
    let (_dir, calendar) = fixture(
        "BEGIN:VEVENT
UID:sync
DTSTART;TZID=America/New_York:20260302T090000
DURATION:PT1H
SUMMARY:Sync
RRULE:FREQ=WEEKLY;BYDAY=MO,WE;COUNT=6
EXDATE;TZID=America/New_York:20260304T090000
END:VEVENT
BEGIN:VEVENT
UID:sync
RECURRENCE-ID:20260311T130000Z
STATUS:CANCELLED
END:VEVENT
BEGIN:VEVENT
UID:sync
RECURRENCE-ID:20260316T130000Z
DTSTART:20260316T160000Z
SUMMARY:Moved
END:VEVENT",
    );
    let results = rows(&calendar, "", 10);
    assert_eq!(results.len(), 4);
    for (row, time) in results.iter().zip([
        "03-02 14:00–15:00",
        "03-09 13:00–14:00",
        "03-16 16:00",
        "03-18 13:00",
    ]) {
        assert!(row.subtitle.as_ref().unwrap().contains(time));
    }
    assert_eq!(results[2].title, "Moved");
}

#[test]
fn calendar_ongoing_filtered_and_limited_in_time_order() {
    let (_dir, calendar) = fixture(
        "BEGIN:VEVENT
DTSTART:20260303T090000
SUMMARY:Later
LOCATION:Room B
END:VEVENT
BEGIN:VEVENT
DTSTART:20260301T123000Z
DTEND:20260301T133000Z
SUMMARY:Finished
END:VEVENT
BEGIN:VEVENT
DTSTART;VALUE=DATE:20260301
SUMMARY:Offsite
END:VEVENT
BEGIN:VEVENT
DTSTART:20260301T130000Z
DURATION:PT1H
SUMMARY:Current
LOCATION:Room A
RRULE:FREQ=DAILY;INTERVAL=2;UNTIL=20260303T130000Z
END:VEVENT
BEGIN:VEVENT
DTSTART;TZID=Invalid/Zone:20260305T100000
SUMMARY:Unknown
END:VEVENT",
    );
    let results = rows(&calendar, "", 10);
    assert_eq!(
        results.iter().map(|r| r.title.as_str()).collect::<Vec<_>>(),
        ["Offsite", "Current", "Later", "Current"]
    );
    assert!(results[0].subtitle.as_ref().unwrap().contains("All day"));
    assert_eq!(rows(&calendar, "ROOM", 1)[0].title, "Current");
    assert!(calendar.search("", 10, &|| true).unwrap().is_empty());
}

#[test]
fn calendar_config_and_empty_search() {
    let (_dir, calendar) = fixture(
        "BEGIN:VEVENT\nDTSTART:20000101T120000Z\nRRULE:FREQ=DAILY\nSUMMARY:Daily\nEND:VEVENT",
    );
    let backend = Arc::new(cast_platform::MockPlatformBackend::default());
    let mut config = AeroCastConfig::default_for_profile(backend.profile());
    let prefs = &mut config
        .plugin_overrides
        .entry(ID.into())
        .or_default()
        .preferences;
    prefs.insert("sources".into(), calendar.sources[0].display().to_string());
    prefs.insert("days".into(), "2".into());
    let provider = plugin(&config, backend);
    assert!(provider.search_on_empty());
    assert!(
        provider
            .search_placeholder(&provider.root_items()[0].stable_key, "search")
            .is_some()
    );
    let manifest = provider.manifest();
    assert!(manifest.capabilities.clipboard_write);
    assert_eq!(manifest.capabilities.filesystem_read.len(), 1);
    assert!(!provider.search("", 5, &|| false).unwrap().is_empty());
}

#[test]
fn calendar_date_only_until_windows_mozilla_tz_equal_all_day_and_exdate() {
    let (_dir, calendar) = fixture(
        "BEGIN:VEVENT
DTSTART;X-NOTE=\"a;TZID=Bad\";TZID=\"Eastern Standard Time\":20260302T090000
DURATION:PT1H
SUMMARY:WindowsTZ
RRULE:FREQ=DAILY;UNTIL=20260303
EXDATE:NOT-A-DATE
END:VEVENT
BEGIN:VEVENT
DTSTART;TZID=/mozilla.org/20050126_1/America/New_York:20260304T100000
DURATION:PT30M
SUMMARY:MozillaTZ
END:VEVENT
BEGIN:VEVENT
DTSTART;VALUE=DATE:20260301
DTEND;VALUE=DATE:20260301
SUMMARY:SingleAllDay
END:VEVENT",
    );
    let results = rows(&calendar, "", 10);
    assert_eq!(
        results.iter().map(|r| r.title.as_str()).collect::<Vec<_>>(),
        ["SingleAllDay", "WindowsTZ", "WindowsTZ", "MozillaTZ"]
    );
    // Date-only UNTIL=20260303 must include the 2026-03-03 09:00 EST (14:00 UTC) instance.
    assert!(
        results[2]
            .subtitle
            .as_ref()
            .unwrap()
            .contains("03-03 14:00")
    );
    assert!(
        results[3]
            .subtitle
            .as_ref()
            .unwrap()
            .contains("03-04 15:00")
    );
}

#[test]
fn calendar_recurrence_bymonth_bymonthday_and_ordinal_byday() {
    let (_dir, calendar) = fixture(
        "BEGIN:VEVENT
DTSTART:20260101T100000Z
DURATION:PT30M
SUMMARY:SecondTuesday
RRULE:FREQ=MONTHLY;BYDAY=2TU
END:VEVENT
BEGIN:VEVENT
DTSTART:20260101T110000Z
DURATION:PT30M
SUMMARY:LastFriday
RRULE:FREQ=MONTHLY;BYDAY=-1FR
END:VEVENT
BEGIN:VEVENT
DTSTART:20260101T120000Z
DURATION:PT30M
SUMMARY:MonthEnd
RRULE:FREQ=MONTHLY;BYMONTHDAY=-1
END:VEVENT
BEGIN:VEVENT
DTSTART:20250301T150000Z
DURATION:PT30M
SUMMARY:MarchIdes
RRULE:FREQ=YEARLY;BYMONTH=3;BYMONTHDAY=15
END:VEVENT",
    );
    // March 2026: 2nd Tuesday is Mar 10, Ides is Mar 15, last Friday is Mar 27, month end is Mar 31.
    let results = rows(&calendar, "", 10);
    assert_eq!(
        results.iter().map(|r| r.title.as_str()).collect::<Vec<_>>(),
        ["SecondTuesday", "MarchIdes", "LastFriday", "MonthEnd"]
    );
    assert!(results[0].subtitle.as_ref().unwrap().contains("2026-03-10"));
    assert!(results[1].subtitle.as_ref().unwrap().contains("2026-03-15"));
    assert!(results[2].subtitle.as_ref().unwrap().contains("2026-03-27"));
    assert!(results[3].subtitle.as_ref().unwrap().contains("2026-03-31"));
}

#[test]
fn calendar_fails_closed_when_session_locked() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("agenda.ics");
    std::fs::write(
        &path,
        "BEGIN:VCALENDAR\nBEGIN:VEVENT\nDTSTART:20260302T100000Z\nSUMMARY:Private\nEND:VEVENT\nEND:VCALENDAR\n",
    )
    .unwrap();
    let backend = Arc::new(cast_platform::MockPlatformBackend::default());
    let calendar = Calendar {
        display: DisplayOptions::default(),
        sources: vec![path],
        feeds: vec![],
        eventkit: EventKitMode::Off,
        days: 30,
        backend: backend.clone(),
        cache: Mutex::default(),
        feed_cache: Mutex::default(),
        eventkit_cache: Mutex::default(),
    };
    let initial = rows(&calendar, "", 10);
    assert_eq!(initial.len(), 1);
    assert_eq!(calendar.cache.lock().unwrap().len(), 1);

    *backend.locked.lock().unwrap() = true;
    assert!(rows(&calendar, "", 10).is_empty());
    assert!(calendar.cache.lock().unwrap().is_empty());
    assert!(matches!(
        calendar.execute(&initial[0].stable_key, "copy", &initial[0].payload, None),
        PluginActionOutcome::Error(msg) if msg == "Session locked"
    ));
}

#[test]
fn calendar_default_event_date_time_rounds_up_to_half_hour_and_rolls_midnight() {
    for (input, expected_date, expected_time) in [
        ("2026-03-05T09:00:00Z", "2026-03-05", "9:00 AM"),
        ("2026-03-05T09:00:01Z", "2026-03-05", "9:30 AM"),
        ("2026-03-05T09:12:00Z", "2026-03-05", "9:30 AM"),
        ("2026-03-05T09:30:00Z", "2026-03-05", "9:30 AM"),
        ("2026-03-05T09:30:01Z", "2026-03-05", "10:00 AM"),
        ("2026-03-05T13:15:00Z", "2026-03-05", "1:30 PM"),
        ("2026-03-05T23:35:00Z", "2026-03-06", "12:00 AM"),
        ("2026-12-31T23:45:00Z", "2027-01-01", "12:00 AM"),
    ] {
        let ts: Timestamp = input.parse().unwrap();
        let zoned = ts.to_zoned(TimeZone::UTC);
        let (date, time) = default_event_date_time(&zoned);
        assert_eq!(date, expected_date, "date mismatch for {input}");
        assert_eq!(time, expected_time, "time mismatch for {input}");
    }
}

#[test]
fn calendar_event_form_accepts_12h_am_pm_and_all_day() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("events.ics");
    let backend = Arc::new(cast_platform::MockPlatformBackend::default());
    let calendar = Calendar {
        display: DisplayOptions::default(),
        sources: vec![path.clone()],
        feeds: vec![],
        eventkit: EventKitMode::Off,
        days: 30,
        backend,
        cache: Mutex::default(),
        feed_cache: Mutex::default(),
        eventkit_cache: Mutex::default(),
    };
    let key = StableCommandKey::new(ID, "create");

    let pm_vals = BTreeMap::from([
        ("title".into(), "Design Review".into()),
        ("date".into(), "2026-03-10".into()),
        ("time".into(), "2:30 PM".into()),
        ("duration".into(), "45".into()),
    ]);
    assert!(matches!(
        calendar.submit_form(&key, &pm_vals, &|| false),
        PluginActionOutcome::Done { .. }
    ));

    let all_day_vals = BTreeMap::from([
        ("title".into(), "Company Offsite".into()),
        ("date".into(), "2026-03-11".into()),
        ("time".into(), "all-day".into()),
    ]);
    assert!(matches!(
        calendar.submit_form(&key, &all_day_vals, &|| false),
        PluginActionOutcome::Done { .. }
    ));

    let raw = std::fs::read_to_string(&path).unwrap();
    assert!(raw.contains("DTSTART:20260310T143000"));
    assert!(raw.contains("DTEND:20260310T151500"));
    assert!(raw.contains("DTSTART;VALUE=DATE:20260311"));
    assert!(raw.contains("DTEND;VALUE=DATE:20260312"));

    let mut handoff = all_day_vals;
    handoff.insert("destination".into(), "google".into());
    let PluginActionOutcome::OpenTarget { target, .. } =
        calendar.submit_form(&key, &handoff, &|| false)
    else {
        panic!("expected Google draft")
    };
    assert_eq!(
        Url::parse(&target).unwrap().host_str(),
        Some("calendar.google.com")
    );
    handoff.insert("destination".into(), "ical".into());
    let PluginActionOutcome::OpenTarget { target, .. } =
        calendar.submit_form(&key, &handoff, &|| false)
    else {
        panic!("expected iCalendar import")
    };
    let import = std::fs::read_to_string(&target).unwrap();
    std::fs::remove_file(&target).unwrap();
    assert!(import.contains("SUMMARY:Company Offsite"));
    assert!(!import.contains("Design Review"));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), raw);
}

#[test]
fn join_is_default_only_within_15_minutes_otherwise_open_in_app_with_secondary_actions() {
    let (_dir, calendar) = fixture("");
    let now: Timestamp = "2026-12-30T17:00:00Z".parse().unwrap();
    let at = |minutes: i64| {
        now.checked_add(minutes.minutes())
            .unwrap()
            .to_zoned(TimeZone::UTC)
    };
    let mut events = ConnectedEvents::default();
    // Ongoing meeting (-5m): Join Meeting is primary, Open in Google Calendar is Mod+Enter.
    events.add_with_app(
        "Ongoing Standup".into(),
        (at(-5), at(25)),
        false,
        "Room A".into(),
        "Check https://docs.example.com/agenda".into(),
        vec!["https://meet.google.com/abc-defg-hij".into()],
        Some("https://calendar.google.com/calendar/event?eid=b25nb2luZw".into()),
        Some("Google Calendar".into()),
    );
    // Starting in exactly 15m: Join Meeting is primary.
    events.add_with_app(
        "Imminent Sync".into(),
        (at(15), at(45)),
        false,
        String::new(),
        String::new(),
        vec!["https://zoom.us/j/123456".into()],
        Some("https://calendar.google.com/calendar/event?eid=aW1taW5lbnQ".into()),
        Some("Google Calendar".into()),
    );
    // Starting in 16m: Open in Google Calendar is primary, Join Meeting is secondary (Mod+Enter).
    events.add_with_app(
        "Later Sync".into(),
        (at(16), at(46)),
        false,
        "123 Main St".into(),
        "Pay at https://venmo.com/pay".into(),
        vec!["https://teams.microsoft.com/meet/123".into()],
        Some("https://calendar.google.com/calendar/event?eid=bGF0ZXI".into()),
        Some("Google Calendar".into()),
    );
    // All-day non-meeting event: Open in Google Calendar is primary, View Event is Mod+Enter.
    events.add_with_app(
        "Pay Bills (inc Venmo)".into(),
        (at(24 * 60), at(48 * 60)),
        true,
        String::new(),
        "Pay rent and utilities at https://venmo.com".into(),
        vec![],
        Some("https://calendar.google.com/calendar/r/day/2026/12/31".into()),
        Some("Google Calendar".into()),
    );

    let rows = calendar
        .agenda_with("", 10, &|| false, now, TimeZone::UTC, &events, false)
        .unwrap();
    assert_eq!(rows.len(), 4);

    // 1. Ongoing meeting -> join primary, open secondary
    assert_eq!(rows[0].title, "Ongoing Standup");
    assert_eq!(rows[0].actions[0].id.0, "join");
    assert_eq!(rows[0].actions[0].shortcut.as_deref(), Some("Enter"));
    assert_eq!(rows[0].actions[1].id.0, "open");
    assert_eq!(rows[0].actions[1].title, "Open in Google Calendar");
    assert_eq!(rows[0].actions[1].shortcut.as_deref(), Some("Mod+Enter"));

    // 2. Starting in 15m -> join primary
    assert_eq!(rows[1].title, "Imminent Sync");
    assert_eq!(rows[1].actions[0].id.0, "join");
    assert_eq!(rows[1].actions[1].id.0, "open");

    // 3. Starting in 16m -> open primary, join secondary, plus detail/open-link/open-maps/duplicate/copy*
    assert_eq!(rows[2].title, "Later Sync");
    let ids: Vec<_> = rows[2].actions.iter().map(|a| a.id.0.as_str()).collect();
    assert_eq!(
        ids,
        [
            "open",
            "join",
            "detail",
            "open-link",
            "open-maps",
            "duplicate",
            "copy",
            "copy-meeting",
            "copy-location",
            "copy-notes",
            "copy-title",
            "copy-date",
            "copy-time",
            "copy-calendar",
            "copy-link",
        ]
    );
    assert_eq!(rows[2].actions[0].title, "Open in Google Calendar");
    assert_eq!(rows[2].actions[0].shortcut.as_deref(), Some("Enter"));
    assert_eq!(rows[2].actions[1].shortcut.as_deref(), Some("Mod+Enter"));
    assert!(matches!(
        calendar.execute(&rows[2].stable_key, "open", &rows[2].payload, None),
        PluginActionOutcome::OpenTarget { target, .. }
            if target == "https://calendar.google.com/calendar/event?eid=bGF0ZXI"
    ));
    assert!(matches!(
        calendar.execute(&rows[2].stable_key, "open-link", &rows[2].payload, None),
        PluginActionOutcome::OpenTarget { target, .. }
            if target == "https://venmo.com/pay"
    ));
    assert!(matches!(
        calendar.execute(&rows[2].stable_key, "open-maps", &rows[2].payload, None),
        PluginActionOutcome::OpenTarget { target, .. }
            if target.contains("123+Main+St")
    ));
    assert!(matches!(
        calendar.execute(&rows[2].stable_key, "copy-meeting", &rows[2].payload, None),
        PluginActionOutcome::CopyToClipboard { text, .. }
            if text == "https://teams.microsoft.com/meet/123"
    ));
    assert!(matches!(
        calendar.execute(&rows[2].stable_key, "copy-location", &rows[2].payload, None),
        PluginActionOutcome::CopyToClipboard { text, .. }
            if text == "123 Main St"
    ));
    assert!(matches!(
        calendar.execute(&rows[2].stable_key, "copy-notes", &rows[2].payload, None),
        PluginActionOutcome::CopyToClipboard { text, .. }
            if text == "Pay at https://venmo.com/pay"
    ));

    // Detail view omits "detail" itself and uses "copy-event" to avoid DetailCopy interception.
    let PluginActionOutcome::PushDetailWithActions {
        title,
        markdown,
        metadata,
        actions,
        ..
    } = calendar.execute(&rows[2].stable_key, "detail", &rows[2].payload, None)
    else {
        panic!("expected PushDetailWithActions");
    };
    assert_eq!(title, "Later Sync");
    assert_eq!(markdown, "Pay at https://venmo.com/pay");
    assert!(metadata.iter().any(|(k, v)| k == "Calendar" && v == "Google Calendar"));
    assert!(metadata.iter().any(|(k, v)| k == "Location" && v == "123 Main St"));
    assert!(metadata.iter().any(|(k, v)| k == "Meeting" && v == "teams.microsoft.com"));
    assert!(metadata.iter().any(|(k, v)| k == "Link" && v == "venmo.com"));
    assert!(!actions.iter().any(|a| a.id.0 == "detail" || a.id.0 == "copy"));
    assert!(actions.iter().any(|a| a.id.0 == "copy-event"));
    for (id, expected) in [
        ("copy-title", "Later Sync"),
        ("copy-calendar", "Google Calendar"),
        ("copy-link", "https://venmo.com/pay"),
        ("copy-date", rows[2].payload["date"].as_str()),
        ("copy-time", rows[2].payload["time"].as_str()),
    ] {
        assert!(actions.iter().any(|a| a.id.0 == id));
        assert!(matches!(
            calendar.execute(&rows[2].stable_key, id, &rows[2].payload, None),
            PluginActionOutcome::CopyToClipboard { text, .. } if text == expected
        ));
    }
    let mut all_day = rows[2].payload.clone();
    all_day.insert("time".into(), "All Day".into());
    all_day.insert("web_link".into(), "file:///private".into());
    for id in ["copy-time", "copy-link"] {
        assert!(!build_event_actions(&all_day, false, true).iter().any(|a| a.id.0 == id));
        assert!(matches!(
            calendar.execute(&rows[2].stable_key, id, &all_day, None),
            PluginActionOutcome::Error(_)
        ));
    }
    assert_eq!(actions[0].id.0, "open");
    assert!(matches!(
        calendar.execute(&rows[2].stable_key, "copy-event", &rows[2].payload, None),
        PluginActionOutcome::CopyToClipboard { .. }
    ));

    // Duplicate Event returns a pre-filled form and submits via builtin.calendar:search.
    let PluginActionOutcome::PushForm { fields, .. } =
        calendar.execute(&rows[2].stable_key, "duplicate", &rows[2].payload, None)
    else {
        panic!("expected PushForm for duplicate");
    };
    assert_eq!(
        fields.iter().find(|f| f.id == "title").unwrap().value,
        "Later Sync"
    );
    assert_eq!(
        fields.iter().find(|f| f.id == "location").unwrap().value,
        "123 Main St"
    );
    assert_eq!(
        fields.iter().find(|f| f.id == "notes").unwrap().value,
        "Pay at https://venmo.com/pay"
    );
    let submit_vals = BTreeMap::from([
        ("title".into(), "Later Sync Copy".into()),
        ("destination".into(), "local".into()),
        ("date".into(), "2026-12-31".into()),
        ("time".into(), "5:16 PM".into()),
        ("duration".into(), "30".into()),
    ]);
    assert!(matches!(
        calendar.submit_form(&rows[2].stable_key, &submit_vals, &|| false),
        PluginActionOutcome::Done { .. }
    ));

    // 4. All-day Google event -> Open in Google Calendar primary, View Event Mod+Enter
    assert_eq!(rows[3].title, "Pay Bills (inc Venmo)");
    assert_eq!(rows[3].actions[0].id.0, "open");
    assert_eq!(rows[3].actions[1].id.0, "detail");
    assert!(matches!(
        calendar.execute(&rows[3].stable_key, "open", &rows[3].payload, None),
        PluginActionOutcome::OpenTarget { target, .. }
            if target == "https://calendar.google.com/calendar/r/day/2026/12/31"
    ));
}

#[test]
fn open_and_link_actions_reject_untrusted_payloads_and_parse_eventkit_fields() {
    let (_dir, calendar) = fixture("");
    let key = command().stable_key;
    for bad in [
        "https://evil.example/calendar/event?eid=123",
        "https://calendar.google.com/calendar/u/1/r",
        "https://calendar.google.com/calendar/event?eid=../bad",
        "https://outlook.office365.com/calendar/item/../other",
        "javascript:alert(1)",
    ] {
        let payload = BTreeMap::from([
            ("open_app".into(), "Google Calendar".into()),
            ("open_url".into(), bad.into()),
        ]);
        assert!(
            matches!(
                calendar.execute(&key, "open", &payload, None),
                PluginActionOutcome::Error(_)
            ),
            "expected rejection for {bad}"
        );
    }

    for bad_link in [
        "http://venmo.com",
        "https://user:pass@venmo.com",
        "https://localhost/admin",
        "file:///etc/passwd",
    ] {
        let payload = BTreeMap::from([("web_link".into(), bad_link.into())]);
        assert!(
            matches!(
                calendar.execute(&key, "open-link", &payload, None),
                PluginActionOutcome::Error(_)
            ),
            "expected rejection for {bad_link}"
        );
    }

    let raw = r#"[{
        "title":"Dentist",
        "start":1767114000000,
        "end":1767117600000,
        "all_day":false,
        "location":"500 Pine St",
        "description":"Bring insurance card",
        "uid":"ek-uid-42",
        "url":"https://clinic.example.com/portal",
        "calendar":"Personal"
    }]"#;
    let parsed = parse_eventkit_json(raw, &TimeZone::UTC).unwrap();
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].uid.as_deref(), Some("ek-uid-42"));
    assert_eq!(parsed[0].calendar_name.as_deref(), Some("Personal"));
    assert_eq!(parsed[0].open_app, Some(ics::OpenApp::AppleCalendar));
    assert_eq!(
        parsed[0].web_link.as_ref().map(Url::as_str),
        Some("https://clinic.example.com/portal")
    );
    assert!(feed_open_app("https://calendar.google.com/calendar/ical/abc/basic.ics").is_some());
    assert!(feed_open_app("https://outlook.office365.com/owa/calendar/a/b.ics").is_some());
    assert!(feed_open_app("https://calendar.example.com/private/basic.ics").is_none());
}
