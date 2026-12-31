//! Only conventional Start Menu shortcuts to standard installations qualify.
//! Store apps, virtual shell links, renamed shortcuts and custom install paths
//! may be unavailable. Obsidian selects the vault; setup can still be required.

use cast_platform::{AppCommand, InstalledApp};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub(super) fn matches_shortcut(app: &InstalledApp, command: AppCommand) -> bool {
    let Some(name) = app.app_id.rsplit('/').next() else {
        return false;
    };
    match command {
        AppCommand::NewNote => name == "obsidian.lnk",
        AppCommand::ComposeEmail => matches!(name, "mozilla thunderbird.lnk" | "thunderbird.lnk"),
        AppCommand::OpenHome | AppCommand::OpenDownloads => {
            matches!(name, "file explorer.lnk" | "explorer.lnk")
        }
    }
}

pub(super) fn prepare(
    target: &Path,
    command: AppCommand,
    install_dirs: impl IntoIterator<Item = PathBuf>,
    folder: Option<PathBuf>,
) -> Option<Command> {
    let exe = match command {
        AppCommand::NewNote => "Obsidian/Obsidian.exe",
        AppCommand::ComposeEmail => "Mozilla Thunderbird/thunderbird.exe",
        AppCommand::OpenHome | AppCommand::OpenDownloads => "explorer.exe",
    };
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
    match command {
        AppCommand::NewNote => cmd.arg("obsidian://new"),
        AppCommand::ComposeEmail => cmd.arg("-compose"),
        AppCommand::OpenHome | AppCommand::OpenDownloads => {
            cmd.arg(folder.filter(|p| p.is_absolute() && p.is_dir())?)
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
    fn shortcut_identity_and_target_must_both_match() {
        use AppCommand::*;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::write(root.join("Obsidian.lnk"), []).unwrap();
        let app = crate::discover(&[root.to_owned()]).pop().unwrap();
        assert!(matches_shortcut(&app, NewNote));
        assert!(!matches_shortcut(&app, ComposeEmail));
        let folder = root.join("Home & Downloads");
        fs::create_dir(&folder).unwrap();
        for (exe, action, arg) in [
            ("Obsidian/Obsidian.exe", NewNote, "obsidian://new"),
            (
                "Mozilla Thunderbird/thunderbird.exe",
                ComposeEmail,
                "-compose",
            ),
            ("explorer.exe", OpenHome, folder.to_str().unwrap()),
            ("explorer.exe", OpenDownloads, folder.to_str().unwrap()),
        ] {
            let path = root.join(exe);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, []).unwrap();
            let build = |p: &Path| prepare(p, action, [root.to_owned()], Some(folder.clone()));
            let cmd = build(&path).unwrap();
            assert_eq!(cmd.get_program(), path.as_os_str());
            assert!(cmd.get_args().eq([arg]));
            assert!(build(&root.join("other").join(exe)).is_none());
            fs::remove_file(&path).unwrap();
            assert!(build(&path).is_none());
        }
    }
}
