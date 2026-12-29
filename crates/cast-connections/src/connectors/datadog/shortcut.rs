//! Browser handoffs only. The selected site does not identify an organization.
use crate::*;

#[derive(Clone, Copy)]
pub enum View {
    Dashboards,
    TriggeredMonitors,
}

/// Use an explicitly configured Datadog site code, never launcher text.
pub fn shortcut(site: &str, view: View) -> Option<(Display, Action)> {
    let host = match site {
        "US1" => "app.datadoghq.com",
        "US3" => "us3.datadoghq.com",
        "US5" => "us5.datadoghq.com",
        "EU1" => "app.datadoghq.eu",
        "US1-FED" => "app.ddog-gov.com",
        "US2-FED" => "us2.ddog-gov.com",
        "AP1" => "ap1.datadoghq.com",
        "AP2" => "ap2.datadoghq.com",
        "UK1" => "uk1.datadoghq.com",
        _ => return None,
    };
    let (label, path) = match view {
        View::Dashboards => ("Dashboards", "/dashboard/lists"),
        View::TriggeredMonitors => ("Triggered monitors", "/monitors/triggered"),
    };
    Some((
        Display {
            title: format!("Datadog {label} · Open in app"),
            detail: format!("{site} · Uses your browser session"),
        },
        Action::Open(format!("https://{host}{path}")),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_only_the_selected_site_and_view() {
        for (site, expected) in [
            ("US1", "https://app.datadoghq.com"),
            ("EU1", "https://app.datadoghq.eu"),
            ("US2-FED", "https://us2.ddog-gov.com"),
            ("AP1", "https://ap1.datadoghq.com"),
        ] {
            for (view, path) in [
                (View::Dashboards, "/dashboard/lists"),
                (View::TriggeredMonitors, "/monitors/triggered"),
            ] {
                let (row, action) = shortcut(site, view).unwrap();
                assert!(row.title.contains("Open in app"));
                assert!(row.detail.starts_with(site));
                assert!(matches!(action, Action::Open(url) if url == format!("{expected}{path}")));
            }
        }
    }

    #[test]
    fn rejects_missing_unknown_and_hostile_sites_without_fallback() {
        for site in [
            "",
            "US9",
            "US1\n",
            "https://app.datadoghq.com",
            "US1@evil.invalid",
            "EU1/../login?next=https://evil.invalid",
        ] {
            assert!(shortcut(site, View::Dashboards).is_none());
        }
    }
}
