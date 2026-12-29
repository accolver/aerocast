//! Browser handoff only. Include outside the connected-account registry.
use crate::*;

/// The browser chooses the account. No launcher input goes to Calendly.
pub fn shortcut() -> (Display, Action) {
    (
        Display {
            title: "Calendly · Open in app".into(),
            detail: "Copy a link in Scheduling or choose Meetings to see upcoming bookings.".into(),
        },
        Action::Open("https://calendly.com/event_types/user/me".into()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handoff_matches_the_official_account_link() {
        // Synthetic fixture retaining the signed-in My Account link's relative path.
        let link = serde_json::json!({"label": "My Account", "href": "/event_types/user/me"});
        let (row, action) = shortcut();
        assert!(row.title.contains("Open in app"));
        let Action::Open(url) = action else {
            panic!("expected a browser handoff");
        };
        let path = link["href"].as_str().unwrap();
        assert_eq!(url, format!("https://calendly.com{path}"));
    }
}
