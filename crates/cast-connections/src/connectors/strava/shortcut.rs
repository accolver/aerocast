//! Browser handoff only. Strava chooses the account from the browser session.
use crate::*;

pub fn shortcut() -> (Display, Action) {
    (
        Display {
            title: "Strava · Open in app".into(),
            detail: "Review your latest activity in My Activities using your browser account."
                .into(),
        },
        Action::Open("https://www.strava.com/athlete/training".into()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hands_off_to_my_activities_without_account_or_route_parameters() {
        let (row, action) = shortcut();
        assert!(row.title.contains("Open in app"));
        assert!(row.detail.contains("browser account"));
        assert!(
            matches!(action, Action::Open(url) if url == "https://www.strava.com/athlete/training")
        );
    }
}
