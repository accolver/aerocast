use super::*;
use cast_platform::MockPlatformBackend;
use std::cell::RefCell;

struct Commands(RefCell<Vec<(&'static str, &'static str)>>);

impl Runner for Commands {
    fn run(&self, program: &str, args: &[&str]) -> Result<String, String> {
        let (expected, output) = self.0.borrow_mut().remove(0);
        assert_eq!(format!("{program} {}", args.join(" ")), expected);
        Ok(output.into())
    }
}

fn fixture(profile: OsProfile) -> (tempfile::TempDir, Workspaces, Arc<MockPlatformBackend>) {
    let dir = tempfile::tempdir().unwrap();
    let mut backend = MockPlatformBackend::with_apps(vec![InstalledApp {
        app_id: "org.editor".into(),
        name: "Editor".into(),
        path: "/apps/editor".into(),
        keywords: vec![],
    }]);
    backend.profile = Some(profile);
    let backend = Arc::new(backend);
    let config = AeroCastConfig::default_for_profile(profile);
    let plugin = Workspaces {
        backend: backend.clone(),
        directory: Some(dir.path().into()),
        grid: config.aerogrid,
        client: Some("/usr/local/bin/aerospace".into()),
        schemes: vec!["https".into()],
    };
    (dir, plugin, backend)
}

fn first(plugin: &Workspaces, query: &str) -> BTreeMap<String, String> {
    plugin
        .search(query, 1, &|| false)
        .unwrap()
        .remove(0)
        .payload
}

#[test]
fn grid_capture_and_restore_use_live_ids_and_exclude_other_desktops() {
    let (_dir, p, backend) = fixture(OsProfile::Macos);
    let windows = "/usr/local/bin/aerospace list-windows --all --format %{workspace} %{window-id} %{app-bundle-id} %{window-layout} --json";
    let runner = Commands(RefCell::new(vec![
        (
            "/usr/local/bin/aerospace list-workspaces --all --format %{workspace} %{workspace-is-focused} --json",
            r#"[{"workspace":"B","workspace-is-focused":true}]"#,
        ),
        (
            windows,
            r#"[
            {"workspace":"B","window-id":1,"app-bundle-id":"org.editor","window-layout":"v_tiles"},
            {"workspace":"B","window-id":2,"app-bundle-id":"org.editor","window-layout":"floating"},
            {"workspace":"B","window-id":3,"app-bundle-id":"io.aerocast.AeroCast","window-layout":"floating"},
            {"workspace":"A","window-id":4,"app-bundle-id":"other","window-layout":"floating"}
        ]"#,
        ),
        ("/usr/local/bin/aerospace workspace -- B", ""),
        (
            windows,
            r#"[
            {"workspace":"B","window-id":2,"app-bundle-id":"org.editor","window-layout":"h_tiles"},
            {"workspace":"B","window-id":8,"app-bundle-id":"org.editor","window-layout":"h_tiles"}
        ]"#,
        ),
        ("/usr/local/bin/aerospace layout --window-id 2 floating", ""),
        ("/usr/local/bin/aerospace layout --window-id 8 v_tiles", ""),
    ]));
    p.run("capture", &first(&p, "Work"), &runner, &|| false)
        .unwrap();
    let (ws, _) = p.load("Work").unwrap();
    assert_eq!(ws.windows.len(), 2);
    assert_eq!(ws.apps, ["org.editor"]);
    p.run("restore", &first(&p, ""), &runner, &|| false)
        .unwrap();
    assert!(backend.launched.lock().unwrap().is_empty());
    assert!(runner.0.borrow().is_empty());
}

#[cfg(unix)]
#[test]
fn grid_socket_override_preserves_absolute_client_and_missing_client_does_not_run() {
    let (_dir, mut p, _) = fixture(OsProfile::Macos);
    p.grid.socket_path = Some("/tmp/test socket".into());
    let runner = Commands(RefCell::new(vec![(
        "/usr/bin/env AEROSPACE_SOCKET=/tmp/test socket /usr/local/bin/aerospace workspace -- Dev",
        "",
    )]));
    let desktop = Desktop::AeroGrid("Dev".into());
    p.switch(&runner, &desktop).unwrap();
    assert!(runner.0.borrow().is_empty());
    p.client = None;
    assert!(p.switch(&runner, &desktop).is_err());
}

#[test]
fn x11_switch_and_geometry_are_scoped_to_the_selected_desktop() {
    let (_dir, mut p, _) = fixture(OsProfile::LinuxX11);
    p.grid.enabled = "off".into();
    let desktops = ("wmctrl -u -d", "0 - DG: ...\n1 * DG: ...");
    let windows = (
        "wmctrl -u -l -x -G",
        "0x01 0 0 0 500 500 app.Other host Title\n0x02 1 30 45 800 600 app.Editor host Secret",
    );
    let runner = Commands(RefCell::new(vec![
        desktops,
        windows,
        desktops,
        ("wmctrl -s 1", ""),
        windows,
        ("wmctrl -i -r 0x2 -e 0,30,45,800,600", ""),
    ]));
    p.run("capture", &first(&p, "Dev"), &runner, &|| false)
        .unwrap();
    let text = fs::read_to_string(p.path("Dev").unwrap()).unwrap();
    assert!(!text.contains("Secret") && !text.contains("Other"));
    p.run("restore", &first(&p, "Dev"), &runner, &|| false)
        .unwrap();
    assert!(runner.0.borrow().is_empty());
}

#[test]
fn launch_sets_revalidate_storage_and_do_not_require_desktop_access() {
    let (_dir, p, backend) = fixture(OsProfile::Windows);
    let runner = Commands(RefCell::default());
    let draft = first(&p, "Reading | Editor | https://example.org/");
    p.run("save", &draft, &runner, &|| false).unwrap();
    assert!(p.run("save", &draft, &runner, &|| false).is_err());
    let row = first(&p, "read");
    p.run("launch", &row, &runner, &|| false).unwrap();
    assert_eq!(*backend.launched.lock().unwrap(), ["org.editor"]);
    assert_eq!(*backend.opened.lock().unwrap(), ["https://example.org/"]);
    fs::write(
        p.path("Reading").unwrap(),
        r#"{"urls":["https://changed.example"]}"#,
    )
    .unwrap();
    assert!(p.run("launch", &row, &runner, &|| false).is_err());
    assert_eq!(backend.opened.lock().unwrap().len(), 1);
    for query in [
        "../Bad",
        "CON",
        "nul",
        "Com1",
        "LPT9",
        "X | javascript:alert(1)",
        "X | http://example.org",
        "X | https://user@example.com",
    ] {
        assert!(p.draft(query).is_err());
    }
    assert!(p.search("", 10, &|| true).unwrap().is_empty());
}

fn windows_fixture(ids: &[(u64, char, bool)]) -> Workspace {
    let windows = ids
        .iter()
        .map(|(id, app, minimized)| {
            serde_json::json!({
                "id": id,
                "app": app.to_string().repeat(64),
                "layout": { "windows": {
                    "rect": [-1920, 0, 1920, 1080],
                    "minimized": minimized,
                    "maximized": true
                }}
            })
        })
        .collect::<Vec<_>>();
    serde_json::from_value(serde_json::json!({"desktop":"windows","windows":windows})).unwrap()
}

#[test]
fn windows_snapshot_reserves_live_handles_scopes_images_and_focuses_in_capture_order() {
    let (_dir, p, _) = fixture(OsProfile::Windows);
    let saved = windows_fixture(&[(1, 'a', true), (2, 'b', false), (3, 'b', false)]);
    p.save("Dev", &saved).unwrap();
    let (saved, _) = p.load("Dev").unwrap();
    let live = windows_fixture(&[
        (2, 'c', false),
        (3, 'b', false),
        (4, 'b', false),
        (1, 'a', true),
    ]);
    let pairs = desktop::matches(&saved.windows, &live.windows);
    assert_eq!(pairs.len(), 3);
    let target = desktop::focus_target(&saved.windows, &pairs).unwrap();
    assert!(std::ptr::eq(target, &live.windows[2]));
    let row = p.search("Dev", 1, &|| false).unwrap().remove(0);
    assert_eq!(row.actions[1].id.0, "focus");
    assert!(
        p.switch(&Commands(RefCell::default()), &Desktop::Windows)
            .is_err()
    );
}

#[test]
fn windows_snapshots_reject_invalid_geometry_identity_and_mixed_adapters() {
    let (_dir, p, _) = fixture(OsProfile::Windows);
    let mut ws = windows_fixture(&[(1, 'b', false)]);
    ws.desktop = Some(Desktop::X11(0));
    assert!(p.validate(&ws).is_err());
    assert!(p.validate(&windows_fixture(&[(0, 'a', false)])).is_err());
    assert!(p.validate(&windows_fixture(&[(1, 'x', false)])).is_err());
    let mut json = serde_json::to_value(windows_fixture(&[(2, 'c', false)])).unwrap();
    json["windows"][0]["layout"]["windows"]["rect"][3] = 0.into();
    assert!(p.validate(&serde_json::from_value(json).unwrap()).is_err());
}

#[test]
fn shortcut_matches_must_be_unique_and_cancellable() {
    let apps: Vec<_> = ["Code", "Browser", "Browser Private"]
        .into_iter()
        .map(|name| InstalledApp {
            app_id: format!("{name}.lnk"),
            name: name.into(),
            path: name.into(),
            keywords: vec![],
        })
        .collect();
    let identify = |app: &InstalledApp| Some(app.name.split(' ').next().unwrap().to_owned());
    let index = shortcut_index(&apps, identify, &|| false).unwrap();
    assert_eq!(index["Code"], Some(&apps[0]));
    assert!(index["Browser"].is_none());
    assert!(shortcut_index(&apps, identify, &|| true).is_err());
}

#[test]
fn x11_reverse_dns_spaced_class_zero_size_and_over_32_windows_capture_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let mut backend = MockPlatformBackend::with_apps(vec![
        InstalledApp {
            app_id: "org.gnome.Terminal.desktop".into(),
            name: "Terminal".into(),
            path: "/usr/bin/gnome-terminal".into(),
            keywords: vec![],
        },
        InstalledApp {
            app_id: "code.desktop".into(),
            name: "Visual Studio Code".into(),
            path: "/usr/bin/code".into(),
            keywords: vec![],
        },
        InstalledApp {
            app_id: "org.onlytail.desktop".into(),
            name: "FooApp".into(),
            path: "/usr/bin/foo".into(),
            keywords: vec![],
        },
    ]);
    backend.profile = Some(OsProfile::LinuxX11);
    let backend = Arc::new(backend);
    let mut config = AeroCastConfig::default_for_profile(OsProfile::LinuxX11);
    config.aerogrid.enabled = "off".into();
    let p = Workspaces {
        backend,
        directory: Some(dir.path().into()),
        grid: config.aerogrid,
        client: None,
        schemes: vec!["https".into()],
    };
    let mut lines = vec![
        // Zero-size helper window and id==0 window and out-of-range coords must be ignored.
        "0x00000000  0 0    0    800  600  app.Editor           myhost ZeroId".to_string(),
        "0x00000001  0 0    0    0    600  app.Editor           myhost ZeroWidth".to_string(),
        "0x00000002  0 0    0    800  0    app.Editor           myhost ZeroHeight".to_string(),
        "0x00000003  0 70000 0   800  600  app.Editor           myhost OutOfRange".to_string(),
        // Reverse-DNS WM_CLASS, spaced WM_CLASS, and tail-matched reverse-DNS WM_CLASS.
        "0x00000010  0 10   20   800  600  org.gnome.Terminal.org.gnome.Terminal myhost bash"
            .to_string(),
        "0x00000011  0 20   30   900  700  code.Visual Studio Code myhost main.rs".to_string(),
        "0x00000012  0 30   40   700  500  net.example.FooApp.net.example.FooApp myhost doc"
            .to_string(),
    ];
    for i in 0..35u32 {
        lines.push(format!(
            "0x{:08x}  0 0    0    600  400  org.gnome.Terminal.org.gnome.Terminal myhost win{i}",
            0x100 + i
        ));
    }
    let wmctrl_out: &'static str = Box::leak(lines.join("\n").into_boxed_str());
    let runner = Commands(RefCell::new(vec![
        ("wmctrl -u -d", "0 * DG: ..."),
        ("wmctrl -u -l -x -G", wmctrl_out),
    ]));
    p.run("capture", &first(&p, "Busy"), &runner, &|| false)
        .unwrap();
    let (ws, _) = p.load("Busy").unwrap();
    assert_eq!(ws.windows.len(), 32);
    assert_eq!(
        ws.apps,
        [
            "org.gnome.Terminal.desktop",
            "code.desktop",
            "org.onlytail.desktop"
        ]
    );
}

#[test]
fn deduplicates_apps_and_search_handles_existing_drafts_and_invalid_prefix() {
    let (_dir, p, _) = fixture(OsProfile::Windows);
    let runner = Commands(RefCell::default());
    // Duplicate apps in user query are deduplicated after resolution.
    let draft = first(&p, "Work | Editor | org.editor");
    p.run("save", &draft, &runner, &|| false).unwrap();
    let (ws, _) = p.load("Work").unwrap();
    assert_eq!(ws.apps, ["org.editor"]);

    // Case-insensitive existing name blocks duplicate create row on "Work | Firefox".
    assert!(p.search("Work | Firefox", 10, &|| false).unwrap().is_empty());
    assert!(p.search("work | Firefox", 10, &|| false).unwrap().is_empty());

    // Saving a workspace whose prefix is a Windows reserved name ("con-work") still surfaces
    // when searching "con" instead of failing the whole search on draft("con").
    let con_draft = first(&p, "con-work | Editor");
    p.run("save", &con_draft, &runner, &|| false).unwrap();
    let rows = p.search("con", 10, &|| false).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].title, "con-work");

    // When no saved workspace matches an invalid name, the draft error is still propagated.
    assert!(p.search("PRN", 10, &|| false).is_err());
    // When query contains '|', draft validation error is still propagated.
    assert!(p.search("Work | http://insecure.example", 10, &|| false).is_err());
}

#[test]
fn capture_stops_adding_window_apps_at_32_combined_apps_and_urls() {
    let dir = tempfile::tempdir().unwrap();
    let installed: Vec<InstalledApp> = (1..=35)
        .map(|i| InstalledApp {
            app_id: format!("org.app{i}"),
            name: format!("App{i}"),
            path: format!("/apps/app{i}").into(),
            keywords: vec![],
        })
        .collect();
    let mut backend = MockPlatformBackend::with_apps(installed);
    backend.profile = Some(OsProfile::Macos);
    let backend = Arc::new(backend);
    let config = AeroCastConfig::default_for_profile(OsProfile::Macos);
    let p = Workspaces {
        backend,
        directory: Some(dir.path().into()),
        grid: config.aerogrid,
        client: Some("/usr/local/bin/aerospace".into()),
        schemes: vec!["https".into()],
    };
    let grid_windows: String = serde_json::to_string(
        &(1..=35u64)
            .map(|i| {
                serde_json::json!({
                    "workspace": "M",
                    "window-id": i,
                    "app-bundle-id": format!("org.app{i}"),
                    "window-layout": "floating",
                })
            })
            .collect::<Vec<_>>(),
    )
    .unwrap();
    let grid_windows: &'static str = Box::leak(grid_windows.into_boxed_str());
    let runner = Commands(RefCell::new(vec![
        (
            "/usr/local/bin/aerospace list-workspaces --all --format %{workspace} %{workspace-is-focused} --json",
            r#"[{"workspace":"M","workspace-is-focused":true}]"#,
        ),
        (
            "/usr/local/bin/aerospace list-windows --all --format %{workspace} %{window-id} %{app-bundle-id} %{window-layout} --json",
            grid_windows,
        ),
    ]));
    let payload = BTreeMap::from([(
        "query".into(),
        "Many | https://a.example | https://b.example".into(),
    )]);
    p.run("capture", &payload, &runner, &|| false).unwrap();
    let (ws, _) = p.load("Many").unwrap();
    assert_eq!(ws.windows.len(), 32);
    assert_eq!(ws.urls.len(), 2);
    assert_eq!(ws.apps.len(), 30);
}
