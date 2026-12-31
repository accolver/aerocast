use super::{AppCommand::*, Command};

macro_rules! command {
    ($operation:ident, $id:literal, $title:literal, $alternate:literal, $($alias:literal),+) => {
        Command {
            operation: $operation,
            id: $id,
            title: $title,
            alternate: $alternate,
            keywords: &[$($alias),+],
        }
    };
}

#[rustfmt::skip]
pub(super) const COMMANDS: &[Command] = &[
    command!(NewNote, "create_note", "Create Note", true, "new note", "blank note"),
    command!(CreateNamedNote, "create_named_note", "Create Named Note", false, "vault", "title"),
    command!(SearchVault, "search_vault", "Search Vault", false, "find notes", "search notes"),
    command!(DailyNote, "daily_note", "Open or Create Daily Note", false, "today", "journal"),
    command!(ComposeEmail, "compose_email", "Compose Email", true, "new message", "new email", "write mail"),
    command!(OpenFriends, "open_friends", "Open Friends", true, "direct messages", "DMs"),
    command!(AccountSettings, "account_settings", "Open Account Settings", false, "my account", "preferences"),
    command!(EditorSettings, "editor_settings", "Edit User Settings", true, "settings.json", "preferences"),
    command!(EditorKeybindings, "editor_keybindings", "Edit Keyboard Shortcuts", false, "keymap.json", "keybindings.json"),
    command!(BrowseExtensions, "browse_extensions", "Browse Extensions", true, "addons", "add-ons", "web store"),
    command!(LikedSongs, "liked_songs", "Open Liked Songs", true, "favorites", "saved tracks"),
    command!(OpenDownloads, "open_downloads", "Open Downloads", true, "downloads folder"),
    command!(OpenHome, "open_home", "Open Home Folder", false, "home directory", "user folder"),
    command!(OpenDesktop, "open_desktop", "Open Desktop Folder", false, "desktop files"),
    command!(OpenDocuments, "open_documents", "Open Documents", false, "documents folder"),
    command!(OpenPictures, "open_pictures", "Open Pictures", false, "photos folder"),
    command!(OpenMusic, "open_music", "Open Music Folder", false, "audio files"),
    command!(OpenVideos, "open_videos", "Open Videos Folder", false, "movies"),
    command!(OpenApplications, "open_applications", "Open Applications Folder", false, "installed apps"),
    command!(OpenLibrary, "open_library", "Open User Library", false, "~/Library"),
    command!(OpenUtilities, "open_utilities", "Open Utilities Folder", false, "system tools"),
];
