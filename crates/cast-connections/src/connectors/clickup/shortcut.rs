//! Local ClickUp Space handoff, outside the OAuth registry.
use crate::{Action, Display};
use std::num::NonZeroU64;

fn id(value: &str) -> Option<NonZeroU64> {
    if value.len() > 20 || value.starts_with('0') || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

/// Both IDs come from explicit local selections, never launcher search text.
pub fn shortcut(workspace: &str, space: &str) -> Option<(Display, Action)> {
    let workspace = id(workspace)?;
    let space = id(space)?;
    Some((
        Display {
            title: format!("ClickUp · Open Space {space} in app"),
            detail: format!("Workspace {workspace} · Use Me Mode in List view for your tasks"),
        },
        Action::Open(format!("https://app.clickup.com/{workspace}/v/o/s/{space}")),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_only_the_selected_workspace_and_space() {
        for (workspace, space, expected) in [
            ("123", "456", "https://app.clickup.com/123/v/o/s/456"),
            ("789", "456", "https://app.clickup.com/789/v/o/s/456"),
            ("789", "910", "https://app.clickup.com/789/v/o/s/910"),
        ] {
            let (row, action) = shortcut(workspace, space).unwrap();
            assert!(row.title.contains(space));
            assert!(row.detail.contains(workspace));
            assert!(row.detail.contains("Me Mode"));
            assert!(matches!(action, Action::Open(url) if url == expected));
        }
    }

    #[test]
    fn rejects_noncanonical_ids_and_link_injection() {
        for invalid in [
            "",
            "0",
            "01",
            "+1",
            "-1",
            "１",
            "1\n",
            "18446744073709551616",
            "https://app.clickup.com/1/v/o/s/2",
            "1/../login",
            "1%2F2",
            "1?next=https://example.invalid",
            "1#2",
        ] {
            assert!(shortcut(invalid, "123").is_none());
            assert!(shortcut("123", invalid).is_none());
        }
    }
}
