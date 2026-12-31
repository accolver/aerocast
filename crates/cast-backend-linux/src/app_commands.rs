//! Only direct native launchers and standard Flatpak exports are recognized.
//! Custom wrappers, AppImages and Snap launchers aren't inferred from display names.
//! Obsidian chooses the vault; a configured vault/mail account may still be required.

use super::{default_application_dirs, parse_desktop_file, split_desktop_exec};
use cast_platform::{AppCommand, InstalledApp, NamedNote};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub(super) fn prepare(
    app: &InstalledApp,
    command: AppCommand,
    note: Option<&NamedNote>,
) -> Option<Command> {
    let launcher = launcher(&app.app_id, command, note)?;
    let mut bins = ["/usr/bin", "/usr/local/bin"].map(PathBuf::from).to_vec();
    let extra = match launcher.0 {
        "obsidian" => Some("/opt/Obsidian"),
        "thunderbird" => Some("/opt/thunderbird"),
        "code" => Some("/usr/share/code"),
        "code-insiders" => Some("/usr/share/code-insiders"),
        "codium" => Some("/usr/share/codium"),
        "cursor" => Some("/usr/share/cursor"),
        "spotify" => Some("/usr/share/spotify"),
        "discord" => Some("/usr/share/discord"),
        "zed" => {
            let home = dirs::home_dir().filter(|p| p.is_absolute())?;
            bins.push(home.join(".local/bin"));
            bins.push(home.join(".local/zed.app/bin"));
            None
        }
        _ => None,
    };
    bins.extend(extra.map(PathBuf::from));
    prepare_in(app, launcher, &default_application_dirs(), &bins)
}

type Launcher = (&'static str, std::ffi::OsString);

fn launcher(id: &str, command: AppCommand, note: Option<&NamedNote>) -> Option<Launcher> {
    use AppCommand::*;
    let (binary, arg) = match (id, command) {
        ("obsidian" | "md.obsidian.Obsidian", _) => ("obsidian", command.obsidian_uri(note)?),
        ("discord" | "com.discordapp.Discord", _) => ("discord", command.discord_uri()?),
        ("thunderbird" | "org.mozilla.Thunderbird", ComposeEmail) => ("thunderbird", "-compose"),
        ("org.gnome.Evolution" | "evolution", ComposeEmail) => ("evolution", "mailto:"),
        ("geary" | "org.gnome.Geary", ComposeEmail) => ("geary", "mailto:"),
        ("spotify" | "com.spotify.Client", LikedSongs) => {
            ("spotify", "--uri=spotify:collection:tracks")
        }
        (_, BrowseExtensions) => {
            let chrome = "https://chromewebstore.google.com/";
            match id {
                "google-chrome" | "com.google.Chrome" => ("google-chrome-stable", chrome),
                "brave-browser" | "com.brave.Browser" => ("brave-browser", chrome),
                "chromium" | "org.chromium.Chromium" => ("chromium", chrome),
                "chromium-browser" => ("chromium-browser", chrome),
                "vivaldi-stable" => ("vivaldi-stable", chrome),
                "microsoft-edge" | "com.microsoft.Edge" => (
                    "microsoft-edge-stable",
                    "https://microsoftedge.microsoft.com/addons/",
                ),
                "firefox" | "org.mozilla.firefox" => {
                    ("firefox", "https://addons.mozilla.org/firefox/")
                }
                "opera" | "com.opera.Opera" => ("opera", "https://addons.opera.com/extensions/"),
                _ => return None,
            }
        }
        (_, EditorSettings | EditorKeybindings) => {
            let (binary, dir) = match id {
                "code" => ("code", "Code/User"),
                "code-insiders" => ("code-insiders", "Code - Insiders/User"),
                "codium" => ("codium", "VSCodium/User"),
                "cursor" => ("cursor", "Cursor/User"),
                "dev.zed.Zed" | "zed" => ("zed", "zed"),
                _ => return None,
            };
            let path = dirs::config_dir()?
                .join(dir)
                .join(command.editor_file(binary == "zed")?);
            return (path.is_absolute() && path.is_file()).then(|| (binary, path.into_os_string()));
        }
        _ => {
            let binary = match id {
                "org.gnome.Nautilus" | "nautilus" => "nautilus",
                "org.kde.dolphin" => "dolphin",
                "thunar" | "Thunar" => "thunar",
                "nemo" => "nemo",
                "pcmanfm" => "pcmanfm",
                "pcmanfm-qt" => "pcmanfm-qt",
                "caja" => "caja",
                _ => return None,
            };
            let folder = match command {
                OpenHome => dirs::home_dir(),
                OpenDownloads => dirs::download_dir(),
                OpenDesktop => dirs::desktop_dir(),
                OpenDocuments => dirs::document_dir(),
                OpenPictures => dirs::picture_dir(),
                OpenMusic => dirs::audio_dir(),
                OpenVideos => dirs::video_dir(),
                _ => None,
            }?;
            return (folder.is_absolute() && folder.is_dir())
                .then(|| (binary, folder.into_os_string()));
        }
    };
    Some((binary, arg.into()))
}

fn prepare_in(
    app: &InstalledApp,
    (binary, argument): Launcher,
    roots: &[PathBuf],
    bins: &[PathBuf],
) -> Option<Command> {
    let id = app.app_id.as_str();
    let root = roots
        .iter()
        .find(|root| root.is_absolute() && root.join(format!("{id}.desktop")) == app.path)?;
    let src = std::fs::read_to_string(&app.path).ok()?;
    let entry = parse_desktop_file(&src, id, &app.path)?;
    if entry.terminal
        || !entry.is_visible_in(&super::current_desktop_list())
        || entry
            .try_exec
            .as_deref()
            .is_some_and(|exe| !super::executable_exists(exe))
    {
        return None;
    }
    let argv = split_desktop_exec(&entry.exec, &entry.name, &app.path);
    let program = Path::new(argv.first()?);
    let flatpak = program.file_name()? == "flatpak";
    let expected = if flatpak {
        "flatpak"
    } else if binary == "discord" && program == Path::new("/usr/share/discord/Discord") {
        "Discord"
    } else {
        binary
    };
    let executable = bins.iter().map(|dir| dir.join(expected)).find(|path| {
        (program == Path::new(expected) || program == path)
            && path
                .metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    })?;
    let mut cmd = Command::new(executable);
    if flatpak {
        // Never forward --command, --env or other desktop-supplied options.
        if !matches!(
            id,
            "md.obsidian.Obsidian"
                | "org.mozilla.Thunderbird"
                | "org.gnome.Evolution"
                | "org.gnome.Geary"
                | "com.spotify.Client"
                | "com.discordapp.Discord"
                | "com.google.Chrome"
                | "org.chromium.Chromium"
                | "com.brave.Browser"
                | "com.microsoft.Edge"
                | "org.mozilla.firefox"
                | "com.opera.Opera"
        ) || !root.ends_with("flatpak/exports/share/applications")
            || argv.get(1)?.as_str() != "run"
            || argv.iter().skip(2).find(|arg| !arg.starts_with('-'))? != id
        {
            return None;
        }
        cmd.args(["run", id]);
    }
    cmd.arg(argument);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    Some(cmd)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn verified_launchers_only_receive_fixed_arguments() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("data/flatpak/exports/share/applications");
        fs::create_dir_all(&root).unwrap();
        let roots = std::slice::from_ref(&root);
        let bins = &[temp.path().to_owned()];
        for name in [
            "obsidian",
            "thunderbird",
            "flatpak",
            "dolphin",
            "discord",
            "spotify",
            "firefox",
        ] {
            let path = temp.path().join(name);
            fs::write(&path, []).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let fixture = |id: &str, exec: &str| {
            let path = root.join(format!("{id}.desktop"));
            let src = format!("[Desktop Entry]\nType=Application\nName=Obsidian\nExec={exec}\n");
            fs::write(&path, &src).unwrap();
            parse_desktop_file(&src, id, &path)
                .unwrap()
                .into_installed_app(id.into(), path)
        };
        let prepare = |app: &InstalledApp, command| {
            prepare_in(app, launcher(&app.app_id, command, None)?, roots, bins)
        };
        use AppCommand::*;
        for (id, operation, expected) in [
            ("discord", AccountSettings, "discord://-/settings/account"),
            ("spotify", LikedSongs, "--uri=spotify:collection:tracks"),
            (
                "firefox",
                BrowseExtensions,
                "https://addons.mozilla.org/firefox/",
            ),
        ] {
            let app = fixture(id, &format!("{id} --unexpected %U"));
            assert!(prepare(&app, operation).unwrap().get_args().eq([expected]));
            assert!(prepare(&fixture(id, "obsidian %U"), operation).is_none());
        }
        let app = fixture("obsidian", "obsidian --unexpected %U");
        let cmd = prepare(&app, NewNote).unwrap();
        assert_eq!(cmd.get_program(), temp.path().join("obsidian").as_os_str());
        assert!(cmd.get_args().eq(["obsidian://new"]));
        assert!(
            prepare(&app, DailyNote)
                .unwrap()
                .get_args()
                .eq(["obsidian://daily"])
        );
        assert!(
            prepare(&app, SearchVault)
                .unwrap()
                .get_args()
                .eq(["obsidian://search"])
        );
        assert!(prepare(&app, CreateNamedNote).is_none());
        let note = NamedNote::new("My Vault", "A & B").unwrap();
        let args = launcher("obsidian", CreateNamedNote, Some(&note)).unwrap();
        assert!(
            prepare_in(&app, args, roots, bins)
                .unwrap()
                .get_args()
                .eq(["obsidian://new?vault=My%20Vault&name=A%20%26%20B"])
        );
        assert!(prepare(&app, ComposeEmail).is_none());
        fixture("obsidian", "sh -c obsidian");
        assert!(prepare(&app, NewNote).is_none());
        assert!(prepare(&fixture("other", "obsidian"), NewNote).is_none());
        let mail = fixture("thunderbird", "thunderbird %u");
        assert!(
            prepare(&mail, ComposeEmail)
                .unwrap()
                .get_args()
                .eq(["-compose"])
        );
        let id = "md.obsidian.Obsidian";
        let flat = fixture(
            id,
            "flatpak run --branch=stable md.obsidian.Obsidian @@u %U @@",
        );
        assert!(
            prepare(&flat, NewNote)
                .unwrap()
                .get_args()
                .eq(["run", id, "obsidian://new"])
        );
        fixture(id, "flatpak run other.app md.obsidian.Obsidian");
        assert!(prepare(&flat, NewNote).is_none());
        let files = fixture("org.kde.dolphin", "dolphin %u");
        assert!(prepare(&files, NewNote).is_none());
        if let Some(home) = dirs::home_dir().filter(|p| p.is_absolute() && p.is_dir()) {
            assert!(
                prepare(&files, OpenHome)
                    .unwrap()
                    .get_args()
                    .eq([home.as_os_str()])
            );
        }
    }
}
