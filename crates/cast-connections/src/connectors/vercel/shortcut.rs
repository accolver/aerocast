//! Local handoff only. Vercel updates the selected Git branch alias on deploy.
use crate::*;

/// Require the exact Visit Preview URL, rather than guessing how Vercel
/// normalized a Git ref or shortened a long hostname.
pub fn shortcut(
    project: &str,
    branch_slug: &str,
    scope: &str,
    preview_url: &str,
) -> Option<(Display, Action)> {
    for slug in [project, branch_slug, scope] {
        if slug.is_empty()
            || slug.len() > 63
            || slug.starts_with('-')
            || slug.ends_with('-')
            || !slug
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return None;
        }
    }
    let label = format!("{project}-git-{branch_slug}-{scope}");
    let url = format!("https://{label}.vercel.app");
    if label.len() > 63 || preview_url.strip_suffix('/').unwrap_or(preview_url) != url {
        return None;
    }
    Some((
        Display {
            title: format!("Vercel preview: {project} · {branch_slug}"),
            detail: format!("Open in app · {url}"),
        },
        Action::Open(url),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_each_selected_scope_and_shows_destination() {
        for (scope, url) in [
            ("north", "https://web-git-fix-42-north.vercel.app/"),
            ("south", "https://web-git-fix-42-south.vercel.app"),
        ] {
            let (row, Action::Open(target)) = shortcut("web", "fix-42", scope, url).unwrap() else {
                panic!("expected browser handoff");
            };
            assert_eq!(target, url.trim_end_matches('/'));
            assert_eq!(row.detail, format!("Open in app · {target}"));
            assert!(row.title.contains("fix-42"));
        }
    }

    #[test]
    fn rejects_other_selections_and_non_branch_destinations() {
        for url in [
            "",
            "https://web-git-fix-42-south.vercel.app",
            "https://web-git-main-north.vercel.app",
            "https://web-abc123-north.vercel.app",
            "http://web-git-fix-42-north.vercel.app",
            "https://web-git-fix-42-north.vercel.app.evil.test",
            "https://web-git-fix-42-north.vercel.app@evil.test",
            "https://web-git-fix-42-north.vercel.app/login",
            "https://web-git-fix-42-north.vercel.app/?next=other",
            "https://web-git-fix-42-north.vercel.app#token",
        ] {
            assert!(shortcut("web", "fix-42", "north", url).is_none());
        }
    }

    #[test]
    fn rejects_malformed_or_overlong_labels_even_when_url_matches() {
        for branch in [
            "",
            "-fix",
            "fix-",
            "a.b",
            "a/b",
            "a@b",
            "a\nb",
            &"x".repeat(50),
        ] {
            let url = format!("https://web-git-{branch}-north.vercel.app");
            assert!(shortcut("web", branch, "north", &url).is_none());
        }
    }
}
