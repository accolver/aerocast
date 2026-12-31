//! Run with `cargo test --release -p cast-core --test query_latency -- --ignored --nocapture`.
//! Set `CAST_QUERY_P99_US` to enforce a budget on a dedicated CI runner.
use cast_config::AeroCastConfig;
use cast_core::LauncherState;
use cast_platform::{BackendCapabilities, OsProfile, SimInstant, SimWallTime};
use cast_plugin_api::{CatalogEntry, PluginManifest};
use cast_protocol::{IconSpec, StableCommandKey, UiIntent, ViewNode};
use std::time::Instant;

#[test]
#[ignore = "manual release-mode latency measurement"]
fn query_latency() {
    measure("ASCII", &["a", "app", "app9", "app99", "missing", ""]);
    measure("mixed", &["é", "Édi", "édtr", "éd99", "missing", ""]);
}

fn measure(workload: &str, queries: &[&str]) {
    let mut s = LauncherState::new(
        AeroCastConfig::default_for_profile(OsProfile::Macos),
        BackendCapabilities::all(),
    );
    let manifest = PluginManifest::from_toml_str(
        r#"
        id = "builtin.apps"
        name = "Apps"
        version = "1"
        runtime = "builtin"
    "#,
    )
    .unwrap();
    let pid = manifest.id.clone();
    s.configure_plugins([manifest], &Default::default())
        .unwrap();
    let entries = (0..10_000)
        .map(|n| CatalogEntry {
            stable_key: StableCommandKey::new(pid.as_str(), &n.to_string()),
            plugin_id: pid.clone(),
            title: if workload == "mixed" && n % 10 == 0 {
                format!("Éditeur {n}")
            } else {
                format!("Application {n}")
            },
            subtitle: None,
            keywords: vec!["program".into(), "launcher".into()],
            icon: IconSpec::Emoji("A".into()),
            category: "App".into(),
            priority: 0,
            actions: vec![],
            payload: Default::default(),
        })
        .collect();
    s.set_plugin_entries(&pid, entries, SimWallTime(0)).unwrap();
    s.show(None, SimInstant(0), SimWallTime(0));
    let snap = s.snapshot();
    let Some(ViewNode::List { frame_id, .. }) = snap.active_view else {
        panic!()
    };
    let mut samples = Vec::new();
    for &query in queries.iter().cycle().take(600) {
        let start = Instant::now();
        s.handle_intent(
            UiIntent::QueryChanged {
                session_id: snap.session_id.unwrap(),
                frame_id,
                query: query.into(),
            },
            SimInstant(0),
            SimWallTime(0),
        );
        std::hint::black_box(s.snapshot());
        samples.push(start.elapsed());
    }
    samples.sort_unstable();
    let p99 = samples[samples.len() * 99 / 100 - 1];
    eprintln!(
        "10k {workload} catalog query + snapshot: median {:?}, p95 {:?}, p99 {p99:?}",
        samples[samples.len() / 2], samples[samples.len() * 95 / 100 - 1]
    );
    if let Ok(budget) = std::env::var("CAST_QUERY_P99_US") {
        let limit = std::time::Duration::from_micros(budget.parse().unwrap());
        assert!(p99 <= limit, "{workload} p99 {p99:?} exceeds {limit:?}");
    }
}
