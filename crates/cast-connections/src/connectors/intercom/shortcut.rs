//! Local handoff for a known conversation, outside the OAuth registry.
use crate::{Action, Display};
use std::num::NonZeroU64;

/// Use the workspace app ID and conversation ID selected together locally.
/// Assignment and access are not verified by this shortcut.
pub fn shortcut(workspace: &str, conversation: &str) -> Option<(Display, Action)> {
    if !(1..=32).contains(&workspace.len())
        || !workspace
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        || conversation.len() > 20
        || conversation.starts_with('0')
        || !conversation.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let conversation = conversation.parse::<NonZeroU64>().ok()?;
    Some((
        Display {
            title: format!("Open in Intercom · Conversation {conversation}"),
            detail: format!("Workspace {workspace} · Uses your browser account"),
        },
        Action::Open(format!(
            "https://app.intercom.com/a/inbox/{workspace}/inbox/shared/all/conversation/{conversation}"
        )),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_same_conversation_id_in_the_selected_workspace() {
        for (workspace, expected) in [
            (
                "alpha123",
                "https://app.intercom.com/a/inbox/alpha123/inbox/shared/all/conversation/9007199254740993",
            ),
            (
                "beta4567",
                "https://app.intercom.com/a/inbox/beta4567/inbox/shared/all/conversation/9007199254740993",
            ),
        ] {
            let (row, action) = shortcut(workspace, "9007199254740993").unwrap();
            assert_eq!(
                row.title,
                "Open in Intercom · Conversation 9007199254740993"
            );
            assert!(row.detail.contains(workspace));
            assert!(matches!(action, Action::Open(url) if url == expected));
        }
    }

    #[test]
    fn rejects_urls_path_injection_and_noncanonical_ids() {
        for invalid in [
            "",
            "../login",
            "https://example.invalid",
            "1%2f2",
            "1?redirect=2",
            "1#2",
            "1\n",
            "１",
            "123456789012345678901234567890123",
        ] {
            assert!(shortcut(invalid, "42").is_none());
            assert!(shortcut("alpha123", invalid).is_none());
        }
        for invalid in ["0", "01", "+1", "-1", "abc", "18446744073709551616"] {
            assert!(shortcut("alpha123", invalid).is_none());
        }
    }
}
