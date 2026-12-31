use super::{FINDER_PATH, is_bundle_path, open_in_bundle, parse_app_bundle};
use cast_platform::{AppCommand, InstalledApp, PlatformError};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

pub(super) fn launch(app: &InstalledApp, target: &OsStr) -> Result<(), PlatformError> {
    if !parse_app_bundle(&app.path).is_some_and(|current| current.app_id == app.app_id) {
        return Err(PlatformError::Failed("application bundle changed".into()));
    }
    cast_launch::launch(&mut open_in_bundle(&app.path, target)?)
}

pub(super) fn app_command_target(
    app: &InstalledApp,
    command: AppCommand,
    home: impl FnOnce() -> Option<PathBuf>,
) -> Option<OsString> {
    use AppCommand::*;
    if !is_bundle_path(&app.path) {
        return None;
    }
    let id = app.app_id.as_str();
    let target = match (id, command) {
        ("md.obsidian", _) => command.obsidian_uri(None)?,
        ("com.apple.mail", ComposeEmail)
            if app.path == Path::new("/System/Applications/Mail.app") =>
        {
            "mailto:"
        }
        (
            "com.microsoft.Outlook" | "org.mozilla.thunderbird" | "com.readdle.smartemail-Mac",
            ComposeEmail,
        ) => "mailto:",
        ("com.spotify.client", LikedSongs) => "spotify:collection:tracks",
        ("com.hnc.Discord", _) => command.discord_uri()?,
        (
            "com.google.Chrome"
            | "com.brave.Browser"
            | "org.chromium.Chromium"
            | "com.vivaldi.Vivaldi"
            | "company.thebrowser.Browser",
            BrowseExtensions,
        ) => "https://chromewebstore.google.com/",
        ("com.microsoft.edgemac", BrowseExtensions) => {
            "https://microsoftedge.microsoft.com/addons/"
        }
        (
            "org.mozilla.firefox" | "org.mozilla.firefoxdeveloperedition" | "app.zen-browser.zen",
            BrowseExtensions,
        ) => "https://addons.mozilla.org/firefox/",
        ("com.operasoftware.Opera", BrowseExtensions) => "https://addons.opera.com/extensions/",
        (_, EditorSettings | EditorKeybindings) => {
            let dir = match id {
                "com.microsoft.VSCode" => "Library/Application Support/Code/User",
                "com.microsoft.VSCodeInsiders" => {
                    "Library/Application Support/Code - Insiders/User"
                }
                "com.todesktop.230313mzl4w4u92" => "Library/Application Support/Cursor/User",
                "com.vscodium" => "Library/Application Support/VSCodium/User",
                "dev.zed.Zed" => ".config/zed",
                _ => return None,
            };
            let file = home()?
                .join(dir)
                .join(command.editor_file(id == "dev.zed.Zed")?);
            return (file.is_absolute() && file.is_file()).then(|| file.into_os_string());
        }
        ("com.apple.finder", _) if app.path == Path::new(FINDER_PATH) => {
            let folder = match command {
                OpenHome => "",
                OpenDownloads => "Downloads",
                OpenDesktop => "Desktop",
                OpenDocuments => "Documents",
                OpenPictures => "Pictures",
                OpenMusic => "Music",
                OpenVideos => "Movies",
                OpenLibrary => "Library",
                OpenApplications => return Some("/Applications".into()),
                OpenUtilities => return Some("/System/Applications/Utilities".into()),
                _ => return None,
            };
            let mut path = home().filter(|p| p.is_absolute())?;
            if !folder.is_empty() {
                path.push(folder);
            }
            return Some(path.into_os_string());
        }
        _ => return None,
    };
    Some(target.into())
}
