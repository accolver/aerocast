use cast_config::AeroCastConfig;
use cast_core::LauncherState;
use cast_platform::{BackendCapabilities, FrontmostApp, OsProfile, SimInstant, SimWallTime};

#[test]
fn snippets_paste_only_with_a_live_distinct_preopen_origin_and_capability() {
    let editor = FrontmostApp {
        pid: 42,
        process_start_time: 9,
        app_id: "org.example.editor".into(),
        name: "Editor".into(),
    };
    for caps in [
        BackendCapabilities::empty(),
        BackendCapabilities::SYNTHETIC_PASTE,
    ] {
        for target in [
            None,
            Some(editor.clone()),
            Some(FrontmostApp {
                app_id: "io.aerocast.AeroCast".into(),
                ..editor.clone()
            }),
            Some(FrontmostApp {
                process_start_time: 0,
                ..editor.clone()
            }),
            Some(FrontmostApp {
                pid: 0,
                ..editor.clone()
            }),
        ] {
            let mut state =
                LauncherState::new(AeroCastConfig::default_for_profile(OsProfile::Macos), caps);
            assert!(state.paste_origin().is_none());
            state.show(target.clone(), SimInstant(1), SimWallTime(1));
            let allowed = !caps.is_empty() && target.as_ref() == Some(&editor);
            assert_eq!(state.paste_origin(), allowed.then(|| editor.clone()));
            state.on_session_locked();
            assert!(state.paste_origin().is_none());
        }
    }
}
