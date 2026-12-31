use cast_platform::{AppCommand, InstalledApp, MockPlatformBackend, PlatformBackend, PlatformError};

#[test]
fn default_backend_rejects_native_commands_even_for_known_apps() {
    let backend = MockPlatformBackend::default();
    let app = InstalledApp {
        app_id: "com.apple.mail".into(),
        name: "Mail".into(),
        path: "/System/Applications/Mail.app".into(),
        keywords: vec![],
    };
    assert!(!backend.supports_app_command(&app, AppCommand::ComposeEmail));
    assert!(matches!(
        backend.run_app_command(&app, AppCommand::ComposeEmail),
        Err(PlatformError::Unsupported(_))
    ));
}
