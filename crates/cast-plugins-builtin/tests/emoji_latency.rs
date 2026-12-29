//! Release-only manual measurement of the actual default root providers.
use cast_config::AeroCastConfig;
use cast_core::LauncherState;
use cast_platform::{BackendCapabilities, MockPlatformBackend, OsProfile, SimInstant, SimWallTime};
use cast_plugins_builtin::default_builtin_plugins;
use cast_protocol::{UiIntent, ViewNode};
use std::{collections::HashMap, hint::black_box, sync::Arc, time::Instant};

#[test]
#[expect(clippy::disallowed_types, reason = "Measure real elapsed benchmark time")]
#[ignore = "manual release benchmark"]
fn default_catalog_latency() {
    let cfg =
        AeroCastConfig::parse_for_profile("[scripts]\ndirectories=[]", OsProfile::Macos).unwrap();
    let providers = default_builtin_plugins(Arc::new(MockPlatformBackend::default()), cfg.clone());
    let mut state = LauncherState::new(cfg, BackendCapabilities::all());
    state
        .configure_plugins(providers.iter().map(|p| p.manifest()), &HashMap::new())
        .unwrap();
    let mut count = 0;
    let mut keywords = 0;
    for provider in providers {
        let id = provider.manifest().id;
        if state.plugins().is_active(&id) {
            let entries = provider.root_items();
            count += entries.len();
            keywords += entries.iter().map(|e| e.keywords.len()).sum::<usize>();
            state
                .set_plugin_entries(&id, entries, SimWallTime(10))
                .unwrap();
        }
    }
    assert!(count > 4180);
    eprintln!("default catalog: {count} items, {keywords} keywords");
    state.show(None, SimInstant(1), SimWallTime(10));
    let snap = state.snapshot();
    let Some(ViewNode::List { frame_id, .. }) = snap.active_view else {
        panic!()
    };
    for (label, queries) in [
        (
            "ordinary misses",
            ["zzqx", "nosuchapplication", "xqzv", "never-matches-735"],
        ),
        ("ordinary edits", ["", "s", "se", "set"]),
        ("direct hits", ["launch", "U+2764", "👩", "rocket"]),
        (
            "picker",
            ["emoji ", "emoji woman coder", "emoji U+1F469", "emoji !"],
        ),
    ] {
        let mut samples = Vec::new();
        for (i, q) in queries.into_iter().cycle().take(1040).enumerate() {
            let now = Instant::now();
            state.handle_intent(
                UiIntent::QueryChanged {
                    session_id: snap.session_id.unwrap(),
                    frame_id,
                    query: q.into(),
                },
                SimInstant(1),
                SimWallTime(10),
            );
            black_box(state.snapshot());
            let elapsed = now.elapsed();
            if i >= 40 {
                samples.push(elapsed);
            }
        }
        samples.sort_unstable();
        eprintln!("{label}: median {:?}, p99 {:?}", samples[499], samples[989]);
    }
}
