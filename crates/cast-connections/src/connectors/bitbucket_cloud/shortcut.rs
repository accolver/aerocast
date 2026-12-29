//! Local browser handoff for an explicitly selected Bitbucket Cloud repository.
use crate::*;

/// Accept a configured `workspace/repo_slug`, never a URL or launcher query.
pub fn shortcut(selection: &str) -> Option<(Display, Action)> {
    let (workspace, repo) = selection.split_once('/')?;
    if !valid_slug(workspace)
        || !valid_slug(repo)
        || matches!(
            workspace.to_ascii_lowercase().as_str(),
            "account" | "api" | "dashboard" | "login" | "logout" | "site"
        )
    {
        return None;
    }

    Some((
        Display {
            title: "Bitbucket Cloud · Open in app".into(),
            detail: format!("Pull requests for {workspace}/{repo}"),
        },
        Action::Open(format!(
            "https://bitbucket.org/{workspace}/{repo}/pull-requests/"
        )),
    ))
}

fn valid_slug(value: &str) -> bool {
    value.starts_with(|c: char| c.is_ascii_alphanumeric())
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_repo_name_in_different_workspaces() {
        for (selection, expected) in [
            (
                "team-a/cloud_ui.v2",
                "https://bitbucket.org/team-a/cloud_ui.v2/pull-requests/",
            ),
            (
                "team-b/cloud_ui.v2",
                "https://bitbucket.org/team-b/cloud_ui.v2/pull-requests/",
            ),
        ] {
            let (row, Action::Open(url)) = shortcut(selection).unwrap() else {
                panic!("expected an open action");
            };
            assert!(row.title.contains("Open in app"));
            assert!(row.detail.contains(selection));
            assert_eq!(url, expected);
        }
    }

    #[test]
    fn rejects_invalid_selections_and_route_injection() {
        for selection in [
            "",
            "/repo",
            "team/",
            "team",
            "https://bitbucket.org/team/repo",
            "team@evil.example/repo",
            "team/..",
            "./repo",
            "team/repo/other",
            "team/repo%2Fother",
            "team/repo\\other",
            "team/repo?next=https://evil.example",
            "team/repo#fragment",
            "team/repo\n",
            "SiTe/oauth2",
            "account/signin",
        ] {
            assert!(shortcut(selection).is_none());
        }
    }
}
