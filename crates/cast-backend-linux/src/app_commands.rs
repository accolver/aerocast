//! Only direct native launchers and standard Flatpak exports are recognized.
//! Custom wrappers, AppImages and Snap launchers aren't inferred from display names.
//! Obsidian chooses the vault; a configured vault/mail account may still be required.

use super::{default_application_dirs, parse_desktop_file, split_desktop_exec};
use cast_platform::{AppCommand, InstalledApp};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub(super) fn prepare(app: &InstalledApp, command: AppCommand) -> Option<Command> {
    prepare_in(
        app,
        command,
        &default_application_dirs(),
        &[
            "/usr/bin",
            "/usr/local/bin",
            "/opt/Obsidian",
            "/opt/thunderbird",
        ]
        .map(PathBuf::from),
    )
}

fn prepare_in(
    app: &InstalledApp,
    command: AppCommand,
    roots: &[PathBuf],
    bins: &[PathBuf],
) -> Option<Command> {
    use AppCommand::*;
    let id = app.app_id.as_str();
    let binary = match (id, command) {
        ("obsidian" | "md.obsidian.Obsidian", NewNote) => "obsidian",
        ("thunderbird" | "org.mozilla.Thunderbird", ComposeEmail) => "thunderbird",
        ("org.gnome.Nautilus" | "nautilus", OpenHome | OpenDownloads) => "nautilus",
        ("org.kde.dolphin", OpenHome | OpenDownloads) => "dolphin",
        ("thunar" | "Thunar", OpenHome | OpenDownloads) => "thunar",
        ("nemo", OpenHome | OpenDownloads) => "nemo",
        ("pcmanfm", OpenHome | OpenDownloads) => "pcmanfm",
        _ => return None,
    };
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
    let expected = if flatpak { "flatpak" } else { binary };
    let executable = bins.iter().map(|dir| dir.join(expected)).find(|path| {
        (program == Path::new(expected) || program == path)
            && path
                .metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    })?;
    let mut cmd = Command::new(executable);
    if flatpak {
        // Never forward --command, --env or other desktop-supplied options.
        if !matches!(id, "md.obsidian.Obsidian" | "org.mozilla.Thunderbird")
            || !root.ends_with("flatpak/exports/share/applications")
            || argv.get(1)?.as_str() != "run"
            || argv.iter().skip(2).find(|arg| !arg.starts_with('-'))? != id
        {
            return None;
        }
        cmd.args(["run", id]);
    }
    match command {
        NewNote => cmd.arg("obsidian://new"),
        ComposeEmail => cmd.arg("-compose"),
        OpenHome | OpenDownloads => {
            let folder = if command == OpenHome {
                dirs::home_dir()
            } else {
                dirs::download_dir()
            }?;
            if !folder.is_absolute() || !folder.is_dir() {
                return None;
            }
            cmd.arg(folder)
        }
    };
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
        for name in ["obsidian", "thunderbird", "flatpak", "dolphin"] {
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
        let prepare = |app: &InstalledApp, command| prepare_in(app, command, roots, bins);
        use AppCommand::*;
        let app = fixture("obsidian", "obsidian --unexpected %U");
        let cmd = prepare(&app, NewNote).unwrap();
        assert_eq!(cmd.get_program(), temp.path().join("obsidian").as_os_str());
        assert!(cmd.get_args().eq(["obsidian://new"]));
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
