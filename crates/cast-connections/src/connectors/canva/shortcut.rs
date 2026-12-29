//! Local launcher shortcut. Canva resolves the account and designs in the browser.
use crate::*;

/// Open Canva Home on explicit activation. Never send the launcher query.
pub fn shortcut() -> (Display, Action) {
    (
        Display {
            title: "Canva · Open in app".into(),
            detail: "Find recent designs on Canva Home using your browser account.".into(),
        },
        Action::Open("https://www.canva.com/".into()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_row_identifies_the_handoff_and_opens_only_canva_home() {
        let (row, action) = shortcut();
        assert!(row.title.contains("Open in app"));
        assert!(row.detail.contains("browser account"));
        assert!(matches!(action, Action::Open(url) if url == "https://www.canva.com/"));
    }
}
