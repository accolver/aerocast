/// Native actions scoped to a specific installed application.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum AppCommand {
    NewNote,
    CreateNamedNote,
    SearchVault,
    DailyNote,
    ComposeEmail,
    OpenFriends,
    AccountSettings,
    OpenDownloads,
    OpenHome,
    OpenDesktop,
    OpenDocuments,
    OpenPictures,
    OpenMusic,
    OpenVideos,
    OpenApplications,
    OpenLibrary,
    OpenUtilities,
    EditorSettings,
    EditorKeybindings,
    BrowseExtensions,
    LikedSongs,
}

impl AppCommand {
    pub fn discord_uri(self) -> Option<&'static str> {
        match self {
            Self::OpenFriends => Some("discord://-/channels/@me/"),
            Self::AccountSettings => Some("discord://-/settings/account"),
            _ => None,
        }
    }

    pub fn obsidian_uri(self, note: Option<&NamedNote>) -> Option<&str> {
        match (self, note) {
            (Self::NewNote, None) => Some("obsidian://new"),
            (Self::CreateNamedNote, Some(note)) => Some(&note.0),
            (Self::SearchVault, None) => Some("obsidian://search"),
            (Self::DailyNote, None) => Some("obsidian://daily"),
            _ => None,
        }
    }

    pub fn editor_file(self, zed: bool) -> Option<&'static str> {
        match self {
            Self::EditorSettings => Some("settings.json"),
            Self::EditorKeybindings if zed => Some("keymap.json"),
            Self::EditorKeybindings => Some("keybindings.json"),
            _ => None,
        }
    }
}

/// Only validated leaf names can become query values; callers cannot supply a URL.
pub struct NamedNote(String);

impl NamedNote {
    pub fn new(vault: &str, title: &str) -> Option<Self> {
        fn encode(value: &str) -> Option<String> {
            use std::fmt::Write;
            let base = value.split('.').next()?.trim_end().to_ascii_uppercase();
            if value.is_empty()
                || value.len() > 240
                || value.trim() != value
                || value.starts_with('.')
                || value.ends_with('.')
                || value.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|', '%'])
                || value.chars().any(|c| {
                    c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
                })
                || matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL")
                || matches!(
                    base.as_bytes(),
                    [b'C', b'O', b'M', b'1'..=b'9'] | [b'L', b'P', b'T', b'1'..=b'9']
                )
            {
                return None;
            }
            let mut encoded = String::new();
            for byte in value.bytes() {
                if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
                    encoded.push(char::from(byte));
                } else {
                    write!(encoded, "%{byte:02X}").ok()?;
                }
            }
            Some(encoded)
        }
        Some(Self(format!(
            "obsidian://new?vault={}&name={}",
            encode(vault)?,
            encode(title)?
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_two_encoded_query_values() {
        let note = NamedNote::new("A & B", "Résumé #1+&overwrite=true").unwrap();
        assert_eq!(
            AppCommand::CreateNamedNote.obsidian_uri(Some(&note)),
            Some(
                "obsidian://new?vault=A%20%26%20B&name=R%C3%A9sum%C3%A9%20%231%2B%26overwrite%3Dtrue"
            )
        );
        assert!(AppCommand::CreateNamedNote.obsidian_uri(None).is_none());
        for bad in [
            "",
            " ",
            "..",
            "../file",
            "A\\B",
            "/tmp",
            "C:foo",
            "%2f",
            "NUL.md",
            "a\nb",
            "x.",
            ".secret",
            &"a".repeat(241),
        ] {
            assert!(NamedNote::new(bad, "ok").is_none());
            assert!(NamedNote::new("ok", bad).is_none());
        }
    }
}
