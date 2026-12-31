use super::*;
use cast_script::parse_script_header;

#[cfg(unix)]
mod integration {
    use super::*;
    use cast_protocol::{ActionId, ConfirmFocus};
    use std::{fs, os::unix::fs::PermissionsExt, sync::mpsc::Receiver};

    struct Launcher {
        dir: tempfile::TempDir,
        brain: BrainHost,
        updates: Receiver<Update>,
    }
    impl Launcher {
        fn new(body: &str) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let p = dir.path().join("example.sh");
            fs::write(&p,format!("#!/bin/sh\n# @raycast.schemaVersion 1\n# @raycast.title TestExample\n# @raycast.mode {body}\n")).unwrap();
            fs::set_permissions(p, fs::Permissions::from_mode(0o700)).unwrap();
            let mut config = AeroCastConfig::default_for_profile(OsProfile::Macos);
            config.scripts.directories = vec![dir.path().display().to_string()];
            let backend: Arc<dyn PlatformBackend> =
                Arc::new(cast_platform::MockPlatformBackend::default());
            let (mut state, plugins) = index_catalog(
                config,
                &backend,
                vec![],
                &HashMap::new(),
                CatalogLoad::Startup,
            )
            .unwrap();
            state.show(None, SimInstant(0), SimWallTime(0));
            let mailbox = UiMailbox::new(state.snapshot(), |_| {});
            let (sender, updates) = BrainSender::channel(0);
            let store = Arc::new(Mutex::new(None));
            let brain = BrainHost {
                backend,
                state,
                plugins,
                mailbox,
                workers: Workers::new(&sender, store.clone()),
                store,
                sender,
                boot_instant: Instant::now(),
            };
            Self {
                dir,
                brain,
                updates,
            }
        }
        fn snap(&self) -> UiSnapshot {
            self.brain.mailbox.read_latest().1
        }
        fn activate(&mut self) -> SessionId {
            let session_id = self.snap().session_id.unwrap();
            let Some(ViewNode::List { frame_id, .. }) = self.snap().active_view else {
                panic!()
            };
            self.brain.handle_intent(UiIntent::QueryChanged {
                session_id,
                frame_id,
                query: "TestExample".into(),
            });
            let Some(ViewNode::List { sections, .. }) = self.snap().active_view else {
                panic!()
            };
            let target_item_id = sections
                .iter()
                .flat_map(|s| &s.items)
                .find(|i| i.title == "TestExample")
                .unwrap()
                .id
                .clone();
            self.brain.handle_intent(UiIntent::Activate {
                session_id,
                frame_id,
                target_item_id,
                action_id: ActionId("run".into()),
            });
            session_id
        }
        fn update(&mut self) {
            self.updates.recv_timeout(Duration::from_secs(4)).unwrap()(&mut self.brain);
        }
        fn edit(&mut self, token: u64, edit: Edit) {
            self.brain
                .sender
                .script_edit(self.snap().session_id.unwrap(), token, edit);
            self.update();
        }
    }

    #[test]
    fn overflow_invalidates_form_before_password_can_reach_plain_field() {
        let mut l = Launcher::new(
            "silent\n# @raycast.argument1 {\"type\":\"text\",\"optional\":true}\n# @raycast.argument2 {\"type\":\"password\",\"optional\":true}\ntouch leaked",
        );
        let session = l.activate();
        let Some(ViewNode::Form { frame_id, .. }) = l.snap().active_view else {
            panic!()
        };
        for _ in 0..128 {
            l.brain.sender.tx.try_send(Box::new(|_| {})).unwrap();
        }
        l.brain.sender.script_edit(session, frame_id.0, Edit::Next);
        for _ in 0..128 {
            l.update();
        }
        l.brain.script_tick();
        l.edit(
            frame_id.0,
            Edit::Insert(SecretString::new("private".into())),
        );
        assert!(!format!("{:?}", l.snap()).contains("private"));
        l.edit(frame_id.0, Edit::Submit);
        assert!(
            matches!(l.snap().active_view,Some(ViewNode::Form{validation_errors,..}) if !validation_errors.is_empty())
        );
        l.edit(frame_id.0, Edit::Cancel);
        assert!(!l.brain.script_modal());
    }

    #[test]
    fn cancellation_bypasses_saturated_queue() {
        let mut l = Launcher::new("silent\nsleep 0.4; touch leaked");
        let session = l.activate();
        let Some(ViewNode::Detail { frame_id, .. }) = l.snap().active_view else {
            panic!()
        };
        for _ in 0..128 {
            l.brain.sender.tx.try_send(Box::new(|_| {})).unwrap();
        }
        l.brain
            .sender
            .script_edit(session, frame_id.0, Edit::Cancel);
        std::thread::sleep(Duration::from_millis(650));
        assert!(!l.dir.path().join("leaked").exists());
        l.brain.script_tick();
        assert!(!l.brain.script_modal());
    }

    #[test]
    fn validation_focus_tracks_invalid_field_and_oversize_is_sticky() {
        let mut l = Launcher::new(
            "silent\n# @raycast.argument1 {\"type\":\"password\"}\n# @raycast.argument2 {\"type\":\"text\",\"optional\":true}\ntouch leaked",
        );
        l.activate();
        let Some(ViewNode::Form { frame_id, .. }) = l.snap().active_view else {
            panic!()
        };
        l.edit(frame_id.0, Edit::Next);
        l.edit(frame_id.0, Edit::Submit);
        assert!(
            matches!(l.snap().active_view,Some(ViewNode::Form{fields,validation_errors,..}) if fields[0].label.starts_with('▶') && validation_errors.contains_key("0"))
        );
        l.edit(
            frame_id.0,
            Edit::Insert(SecretString::new("x".repeat(8192))),
        );
        l.edit(frame_id.0, Edit::Insert(SecretString::new("é".into())));
        l.edit(frame_id.0, Edit::Next);
        l.edit(frame_id.0, Edit::Submit);
        assert!(
            matches!(l.snap().active_view,Some(ViewNode::Form{validation_errors,..}) if validation_errors["0"].contains("8192"))
        );
    }

    #[test]
    fn oversized_input_never_executes_prefix() {
        let mut l = Launcher::new("silent\n# @raycast.argument1 {\"type\":\"text\"}\ntouch leaked");
        l.activate();
        let Some(ViewNode::Form { frame_id, .. }) = l.snap().active_view else {
            panic!()
        };
        l.edit(frame_id.0, Edit::Insert(SecretString::new("ok".into())));
        l.edit(
            frame_id.0,
            Edit::Insert(SecretString::new("x".repeat(8192))),
        );
        l.edit(frame_id.0, Edit::Submit);
        assert!(
            matches!(l.snap().active_view,Some(ViewNode::Form{validation_errors,..}) if validation_errors["0"].contains("8192"))
        );
    }

    #[test]
    fn rapid_hide_show_keeps_ownership_until_cancel_ack_then_waits_interval() {
        let mut l = Launcher::new("inline\n# @raycast.refreshTime 10s\nsleep 2; echo stale");
        l.brain.script_tick();
        for _ in 0..4 {
            l.brain.handle_ipc(IpcRequest::Hide, None, OsProfile::Macos);
            l.brain.handle_ipc(IpcRequest::Show, None, OsProfile::Macos);
            assert!(l.brain.workers.scripts.refresh.due(100000, true).is_empty());
            l.brain.script_tick();
        }
        l.update();
        assert!(l.brain.script_tick().unwrap() > Duration::from_secs(9));
        assert!(l.brain.workers.scripts.subtitles.is_empty());
    }

    #[test]
    fn compact_reload_waits_for_old_worker_but_not_its_hourly_deadline() {
        let mut l = Launcher::new("inline\n# @raycast.refreshTime 1h\nsleep 10");
        l.brain.script_tick();
        let path = l.dir.path().join("example.sh");
        fs::write(&path, "#!/bin/sh\n# @raycast.schemaVersion 1\n# @raycast.title TestExample\n# @raycast.mode compact\necho updated\n").unwrap();
        let (staged, plugins) = index_catalog(
            l.brain.state.config().clone(),
            &l.brain.backend,
            vec![],
            &HashMap::new(),
            CatalogLoad::Reload,
        )
        .unwrap();
        l.brain.workers.invalidate();
        l.brain.reset_scripts();
        l.brain
            .state
            .install_catalog(staged, l.brain.now_monotonic(), l.brain.now_wall());
        l.brain.plugins = plugins;
        l.brain.handle_ipc(IpcRequest::Show, None, OsProfile::Macos);
        l.brain.script_tick();
        l.activate();
        assert!(!l.brain.script_modal(), "old worker still owns the path");
        l.update();
        l.activate();
        assert!(
            l.brain.script_modal(),
            "compact command inherited hourly deadline"
        );
        l.update();
        assert_eq!(l.snap().toast.unwrap().title, "updated");
    }

    #[test]
    fn successful_compact_exit_kills_redirected_background_child() {
        let mut l =
            Launcher::new("compact\n(sleep 0.4; touch leaked) >/dev/null 2>&1 &\necho finished");
        l.activate();
        l.update();
        assert_eq!(l.snap().toast.unwrap().title, "finished");
        std::thread::sleep(Duration::from_millis(650));
        assert!(!l.dir.path().join("leaked").exists());
    }

    #[test]
    fn password_descendants_do_not_outlive_supervision() {
        let mut l = Launcher::new(
            "silent\n# @raycast.argument1 {\"type\":\"password\"}\n(sleep 0.5; touch leaked) &\necho \"$1\"",
        );
        l.activate();
        let Some(ViewNode::Form { frame_id, .. }) = l.snap().active_view else {
            panic!()
        };
        l.edit(
            frame_id.0,
            Edit::Insert(SecretString::new("password".into())),
        );
        l.edit(frame_id.0, Edit::Submit);
        l.update();
        std::thread::sleep(Duration::from_millis(650));
        assert!(!l.dir.path().join("leaked").exists());
    }

    #[test]
    fn launcher_confirmation_dwell_then_password_form_and_real_argv() {
        let mut l = Launcher::new(
            r#"compact
# @raycast.needsConfirmation true
# @raycast.argument1 {"type":"text","optional":true}
# @raycast.argument2 {"type":"password"}
# @raycast.argument3 {"type":"dropdown","data":[{"title":"North","value":"N /"}],"percentEncoded":true}
test "$#" = 3 && test "$1" = "" && test "$2" = 'secret;$(touch injected)' && test "$3" = 'N%20%2F' && touch passed
echo "$2"; echo "$2" >&2"#,
        );
        let session_id = l.activate();
        let confirm = l.snap().confirmation.unwrap();
        assert_eq!(confirm.focus, ConfirmFocus::Cancel);
        assert!(confirm.message.contains("example.sh"));
        let confirm_gen = confirm.confirm_gen;
        l.brain.handle_intent(UiIntent::ConfirmationToggleFocus {
            session_id,
            confirm_gen,
        });
        let yes = UiIntent::ConfirmationConfirm {
            session_id,
            confirm_gen,
        };
        l.brain.handle_intent(yes.clone());
        assert!(l.snap().confirmation.is_some());
        l.brain.boot_instant -= Duration::from_secs(1);
        l.brain.handle_intent(yes);
        let Some(ViewNode::Form { frame_id, .. }) = l.snap().active_view else {
            panic!()
        };
        l.edit(frame_id.0, Edit::Submit);
        // Validation already moved focus from the optional field to the password.
        assert!(
            matches!(l.snap().active_view, Some(ViewNode::Form { fields,validation_errors,.. })
            if fields[1].label.starts_with('▶') && validation_errors.contains_key("1"))
        );
        l.edit(
            frame_id.0,
            Edit::Insert(SecretString::new("secret;$(touch injected)".into())),
        );
        assert!(
            !serde_json::to_string(&l.snap())
                .unwrap()
                .contains("secret;")
        );
        l.edit(frame_id.0, Edit::Submit);
        l.update();
        assert!(l.dir.path().join("passed").exists());
        assert!(!l.dir.path().join("injected").exists());
        assert_eq!(l.snap().toast.unwrap().title, "Done");
        assert!(!format!("{:?}", l.snap()).contains("secret;"));
    }

    #[test]
    fn cancellation_kills_descendants_and_drops_late_completions() {
        let mut l = Launcher::new("fullOutput\n(sleep 0.7; touch leaked) &\necho started\nwait");
        l.activate();
        let Some(ViewNode::Detail { frame_id, .. }) = l.snap().active_view else {
            panic!()
        };
        let start = Instant::now();
        loop {
            l.brain.script_tick();
            if matches!(l.snap().active_view,Some(ViewNode::Detail{markdown,..}) if markdown.contains("started"))
            {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(2));
            std::thread::sleep(Duration::from_millis(10));
        }
        l.edit(frame_id.0, Edit::Cancel);
        assert!(matches!(l.snap().active_view, Some(ViewNode::List { .. })));
        assert!(l.updates.recv_timeout(Duration::from_millis(900)).is_err());
        assert!(!l.dir.path().join("leaked").exists());
    }

    #[test]
    fn inline_refresh_publishes_subtitle_and_stops_when_hidden() {
        let mut l = Launcher::new("inline\n# @raycast.refreshTime 10s\necho healthy");
        l.brain.script_tick();
        l.update();
        assert!(format!("{:?}", l.snap().active_view).contains("healthy"));
        assert!(l.brain.script_tick().unwrap() > Duration::from_secs(8));
        l.brain.handle_ipc(IpcRequest::Hide, None, OsProfile::Macos);
        l.brain.boot_instant -= Duration::from_secs(12);
        assert_eq!(l.brain.script_tick(), None);
        assert!(l.updates.try_recv().is_err());
        l.brain.handle_ipc(IpcRequest::Show, None, OsProfile::Macos);
        l.brain.script_tick();
        l.update();
        assert!(l.brain.script_tick().unwrap() > Duration::from_secs(8));
    }

    #[test]
    fn lock_purges_form_and_rejects_queued_submit() {
        let mut l =
            Launcher::new("silent\n# @raycast.argument1 {\"type\":\"password\"}\ntouch leaked");
        let session = l.activate();
        let Some(ViewNode::Form { frame_id, .. }) = l.snap().active_view else {
            panic!()
        };
        l.edit(
            frame_id.0,
            Edit::Insert(SecretString::new("sensitive".into())),
        );
        l.brain
            .sender
            .script_edit(session, frame_id.0, Edit::Submit);
        l.brain.sender.session_event(true, &l.brain.mailbox);
        l.update();
        l.update();
        assert!(!l.brain.script_modal());
        assert!(!l.snap().visible);
        assert!(!l.dir.path().join("leaked").exists());
    }
}

#[test]
fn form_masks_secrets_and_cycles_choices_without_query_input() {
    let m=parse_script_header(r#"# @raycast.schemaVersion 1
# @raycast.title Test
# @raycast.mode silent
# @raycast.argument1 {"type":"password","placeholder":"Token"}
# @raycast.argument2 {"type":"dropdown","data":[{"title":"East","value":"e"},{"title":"West","value":"w"}]}"#).unwrap();
    let mut form = Form::new(m);
    assert!(form.meta.argv(&form.values).is_err());
    form.edit(Edit::Insert(SecretString::new("secret!".into())));
    form.edit(Edit::Backspace);
    form.edit(Edit::Next);
    form.edit(Edit::Right);
    assert_eq!(form.values[0].expose(), "secret");
    assert_eq!(form.values[1].expose(), "w");
    let snapshot = serde_json::to_string(&form.view(4)).unwrap();
    assert!(!snapshot.contains("secret"));
    assert!(snapshot.contains("West"));
    assert!(snapshot.contains("••••••"));
}

#[test]
fn refresh_limit_no_overlap_and_stale_only() {
    let mut clock = Refresh::default();
    for n in 0..12 {
        assert_eq!(clock.add(n.to_string(), 10), n < 10);
    }
    assert!(clock.due(0, false).is_empty());
    assert_eq!(clock.due(0, true).len(), 10);
    assert!(clock.due(20000, true).is_empty());
    clock.finished("3", 20000);
    assert!(clock.due(29999, true).is_empty());
    assert!(clock.due(30000, false).is_empty());
    assert_eq!(clock.due(50000, true), ["3"]);
}

#[test]
fn reindex_cannot_exceed_global_limit_or_reclaim_before_deadline() {
    let mut clock = Refresh::default();
    for n in 0..10 {
        clock.add(n.to_string(), 10);
    }
    assert_eq!(clock.due(0, true).len(), 10);
    clock.intervals.clear();
    for n in 9..19 {
        clock.add(n.to_string(), 10);
    }
    assert!(clock.due(50000, true).is_empty());
    clock.finished("9", 50000);
    assert!(!clock.claim("9", 59999));
    assert_eq!(clock.due(50000, true).len(), 1);
    assert!(!clock.claim("9", 60000));
    clock.finished("1", 60000);
    assert!(clock.claim("9", 60000));
    assert!(!clock.claim("9", 70000));
}
