//! Explicit desktop handoff, separate from the account broker's HTTPS actions.
use crate::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpenToday;

impl OpenToday {
    /// Pass only this literal to the desktop handler on explicit activation.
    pub const fn uri(self) -> &'static str {
        "todoist://today"
    }
}

pub fn shortcut() -> (Display, OpenToday) {
    (
        Display {
            title: "Todoist Today · Open in app".into(),
            detail: "Show Today in the Todoist desktop app’s current account.".into(),
        },
        OpenToday,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_today_handoff() {
        // Desktop URL schemes: Today is a view, not a task creation command.
        let fixture = serde_json::json!({"scheme": "todoist", "view": "today"});
        let (row, action) = shortcut();
        assert!(row.title.contains("Open in app"));
        assert!(row.detail.contains("current account"));
        let uri = action.uri().parse::<url::Url>().unwrap();
        assert_eq!(uri.scheme(), fixture["scheme"].as_str().unwrap());
        assert_eq!(uri.host_str(), fixture["view"].as_str());
        assert_eq!(uri.as_str(), "todoist://today");
    }
}
