//! Only conventional Start Menu shortcuts to standard installations qualify.
//! Store apps, virtual shell links, renamed shortcuts and custom install paths
//! may be unavailable. Obsidian selects the vault; setup can still be required.

use cast_platform::{AppCommand, InstalledApp, NamedNote};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub(super) enum Root {
    Programs,
    Windows,
    Roaming,
    Local,
}

pub(super) struct Launcher {
    pub root: Root,
    exe: &'static str,
    arg: OsString,
}

pub(super) fn launcher(
    app: &InstalledApp,
    command: AppCommand,
    note: Option<&NamedNote>,
    folder: impl FnOnce(AppCommand) -> Option<PathBuf>,
) -> Option<Launcher> {
    use AppCommand::*;
    let name = app.app_id.rsplit('/').next()?;
    let (exe, arg) = match (name, command) {
        ("obsidian.lnk", _) => ("Obsidian/Obsidian.exe", command.obsidian_uri(note)?),
        ("discord.lnk", _) => {
            return Some(Launcher {
                root: Root::Local,
                exe: "Discord/Update.exe",
                arg: command.discord_uri()?.into(),
            });
        }
        ("mozilla thunderbird.lnk" | "thunderbird.lnk", ComposeEmail) => {
            ("Mozilla Thunderbird/thunderbird.exe", "-compose")
        }
        ("spotify.lnk", LikedSongs) => {
            return Some(Launcher {
                root: Root::Roaming,
                exe: "Spotify/Spotify.exe",
                arg: "--uri=spotify:collection:tracks".into(),
            });
        }
        (
            "file explorer.lnk" | "explorer.lnk",
            OpenHome | OpenDownloads | OpenDesktop | OpenDocuments | OpenPictures | OpenMusic
            | OpenVideos,
        ) => {
            let path = folder(command).filter(|p| p.is_absolute() && p.is_dir())?;
            return Some(Launcher {
                root: Root::Windows,
                exe: "explorer.exe",
                arg: path.into_os_string(),
            });
        }
        (_, EditorSettings | EditorKeybindings) => {
            let (exe, dir) = match name {
                "visual studio code.lnk" => ("Microsoft VS Code/Code.exe", "Code/User"),
                "visual studio code - insiders.lnk" => (
                    "Microsoft VS Code Insiders/Code - Insiders.exe",
                    "Code - Insiders/User",
                ),
                "cursor.lnk" => ("cursor/Cursor.exe", "Cursor/User"),
                "vscodium.lnk" => ("VSCodium/VSCodium.exe", "VSCodium/User"),
                "zed.lnk" => ("Zed/Zed.exe", "Zed"),
                _ => return None,
            };
            let file = folder(command)?
                .join(dir)
                .join(command.editor_file(dir == "Zed")?);
            return (file.is_absolute() && file.is_file()).then(|| Launcher {
                root: Root::Programs,
                exe,
                arg: file.into_os_string(),
            });
        }
        (_, BrowseExtensions) => {
            let chrome = "https://chromewebstore.google.com/";
            match name {
                "google chrome.lnk" => ("Google/Chrome/Application/chrome.exe", chrome),
                "brave.lnk" => ("BraveSoftware/Brave-Browser/Application/brave.exe", chrome),
                "vivaldi.lnk" => ("Vivaldi/Application/vivaldi.exe", chrome),
                "microsoft edge.lnk" => (
                    "Microsoft/Edge/Application/msedge.exe",
                    "https://microsoftedge.microsoft.com/addons/",
                ),
                "firefox.lnk" | "mozilla firefox.lnk" => (
                    "Mozilla Firefox/firefox.exe",
                    "https://addons.mozilla.org/firefox/",
                ),
                _ => return None,
            }
        }
        _ => return None,
    };
    Some(Launcher {
        root: Root::Programs,
        exe,
        arg: arg.into(),
    })
}

pub(super) fn prepare(
    target: &Path,
    Launcher { exe, arg, .. }: Launcher,
    install_dirs: impl IntoIterator<Item = PathBuf>,
) -> Option<Command> {
    let target = target.to_str()?.replace('\\', "/");
    let program = install_dirs
        .into_iter()
        .map(|dir| dir.join(exe))
        .find(|path| {
            path.is_absolute()
                && path
                    .to_str()
                    .is_some_and(|s| s.replace('\\', "/").eq_ignore_ascii_case(&target))
                && path.is_file()
        })?;
    // Never run the shortcut or copy its arguments, working directory or verb.
    let mut cmd = Command::new(program);
    if exe == "Discord/Update.exe" {
        cmd.args(["--processStart", "Discord.exe", "--process-start-args"]);
    }
    cmd.arg(arg);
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
    fn shortcut_identity_and_target_must_both_match() {
        use AppCommand::*;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::write(root.join("Obsidian.lnk"), []).unwrap();
        let mut app = crate::discover(&[root.to_owned()]).pop().unwrap();
        let discord = root.join("Discord/Update.exe");
        fs::create_dir_all(discord.parent().unwrap()).unwrap();
        fs::write(&discord, []).unwrap();
        app.app_id = "discord.lnk".into();
        let friends = launcher(&app, OpenFriends, None, |_| None).unwrap();
        let cmd = prepare(&discord, friends, [root.into()]).unwrap();
        assert!(cmd.get_args().eq([
            "--processStart",
            "Discord.exe",
            "--process-start-args",
            "discord://-/channels/@me/"
        ]));
        app.app_id = "obsidian.lnk".into();
        assert!(matches!(
            launcher(&app, NewNote, None, |_| None).unwrap().root,
            Root::Programs
        ));
        assert!(launcher(&app, ComposeEmail, None, |_| None).is_none());
        let note = NamedNote::new("Work", "Hello World").unwrap();
        let named = launcher(&app, CreateNamedNote, Some(&note), |_| None).unwrap();
        assert_eq!(named.arg, "obsidian://new?vault=Work&name=Hello%20World");
        assert!(launcher(&app, CreateNamedNote, None, |_| None).is_none());
        app.app_id = "cursor.lnk".into();
        assert!(launcher(&app, EditorSettings, None, |_| Some(root.into())).is_none());
        let config = root.join("Cursor/User/settings.json");
        fs::create_dir_all(config.parent().unwrap()).unwrap();
        fs::write(&config, "{}").unwrap();
        let editor = launcher(&app, EditorSettings, None, |_| Some(root.into())).unwrap();
        assert_eq!(editor.arg, config.as_os_str());
        assert!(
            prepare(
                &root.join("Microsoft VS Code/Code.exe"),
                editor,
                [root.into()]
            )
            .is_none()
        );
        let folder = root.join("Home & Downloads");
        fs::create_dir(&folder).unwrap();
        for (name, exe, action, arg) in [
            (
                "obsidian.lnk",
                "Obsidian/Obsidian.exe",
                NewNote,
                "obsidian://new",
            ),
            (
                "obsidian.lnk",
                "Obsidian/Obsidian.exe",
                DailyNote,
                "obsidian://daily",
            ),
            (
                "obsidian.lnk",
                "Obsidian/Obsidian.exe",
                SearchVault,
                "obsidian://search",
            ),
            (
                "firefox.lnk",
                "Mozilla Firefox/firefox.exe",
                BrowseExtensions,
                "https://addons.mozilla.org/firefox/",
            ),
            (
                "spotify.lnk",
                "Spotify/Spotify.exe",
                LikedSongs,
                "--uri=spotify:collection:tracks",
            ),
            (
                "thunderbird.lnk",
                "Mozilla Thunderbird/thunderbird.exe",
                ComposeEmail,
                "-compose",
            ),
            (
                "explorer.lnk",
                "explorer.exe",
                OpenHome,
                folder.to_str().unwrap(),
            ),
            (
                "explorer.lnk",
                "explorer.exe",
                OpenDownloads,
                folder.to_str().unwrap(),
            ),
        ] {
            app.app_id = name.into();
            let path = root.join(exe);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, []).unwrap();
            let build = |p: &Path| {
                prepare(
                    p,
                    launcher(&app, action, None, |_| Some(folder.clone()))?,
                    [root.to_owned()],
                )
            };
            let cmd = build(&path).unwrap();
            assert_eq!(cmd.get_program(), path.as_os_str());
            assert!(cmd.get_args().eq([arg]));
            assert!(build(&root.join("other").join(exe)).is_none());
            fs::remove_file(&path).unwrap();
            assert!(build(&path).is_none());
        }
    }
}
