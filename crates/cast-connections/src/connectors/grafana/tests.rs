use super::*;

#[test]
fn binds_dashboard_to_saved_instance_and_organization() {
    let north =
        ApprovedInstance::new("https://north.invalid", NonZeroU32::new(7).unwrap()).unwrap();
    let south =
        ApprovedInstance::new("https://south.invalid:3000", NonZeroU32::new(9).unwrap()).unwrap();
    let first = "https://north.invalid/d/Ab_9-x/api-health?orgId=7";
    let second = "https://south.invalid:3000/d/Ab_9-x/api-health?orgId=9";
    for (instance, link, wrong) in [(&north, first, second), (&south, second, first)] {
        let (row, Action::Open(target)) = shortcut(instance, link).unwrap() else {
            panic!("expected a dashboard link");
        };
        assert_eq!(target, link);
        assert_eq!(row.title, "Grafana · api-health");
        assert!(row.detail.starts_with("Open in app"));
        assert!(row.detail.contains(instance.origin));
        assert!(shortcut(instance, wrong).is_err());
    }
}

#[test]
fn rejects_noncanonical_origins() {
    for origin in [
        "",
        "http://north.invalid",
        "https://user@north.invalid",
        "https://north.invalid/..",
        "https://north.invalid?orgId=7",
        "https://north.invalid#fragment",
        "https://north.invalid\n",
    ] {
        assert!(ApprovedInstance::new(origin, NonZeroU32::MIN).is_err());
    }
}

#[test]
fn rejects_ambiguous_or_unapproved_destinations() {
    let instance = ApprovedInstance::new("https://north.invalid", NonZeroU32::MIN).unwrap();
    for suffix in [
        "",
        ".evil.invalid/d/x/y?orgId=1",
        "@evil.invalid/d/x/y?orgId=1",
        ":3000/d/x/y?orgId=1",
        "/login?orgId=1",
        "/d//y?orgId=1",
        "/d/x/?orgId=1",
        "/d/../login?orgId=1",
        "/d/x/%2fredirect?orgId=1",
        "/d/x/y\\extra?orgId=1",
        "/d/x/y/extra?orgId=1",
        "/d/x/y",
        "/d/x/y?orgId=2",
        "/d/x/y?orgId=2&orgId=1",
        "/d/x/y?orgId=1#fragment",
        "/d/x/y?orgId=1&redirect=evil",
    ] {
        let link = format!("https://north.invalid{suffix}");
        assert!(shortcut(&instance, &link).is_err(), "{suffix}");
    }
}
