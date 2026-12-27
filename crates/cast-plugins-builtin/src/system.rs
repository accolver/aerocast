//! Closed set of host-resolved commands. No executable or target comes from
//! a plugin payload, query, or the serialized plugin outcome protocol.
use cast_platform::system::{Direction, SystemAction};

#[derive(Clone, Debug)]
pub enum Command {
    Perform(SystemAction),
    Devices(Direction),
    Processes,
    Volume,
    Reload,
    Edit,
    Restart,
    Export,
}
impl Command {
    pub fn destructive(&self) -> bool {
        match self {
            Self::Restart => true,
            Self::Perform(action) => action.destructive(),
            _ => false,
        }
    }
}
use Command::*;
pub(super) const COMMANDS: &[(&str, &str, &str, Command)] = &[
    (
        "lock",
        "Lock Screen",
        "Lock this session",
        Perform(SystemAction::Lock),
    ),
    (
        "sleep",
        "Sleep",
        "Suspend this computer",
        Perform(SystemAction::Sleep),
    ),
    (
        "empty-trash",
        "Empty Trash",
        "Permanently delete all trashed files",
        Perform(SystemAction::EmptyTrash),
    ),
    (
        "dark-mode",
        "Toggle Dark Mode",
        "Switch light and dark appearance",
        Perform(SystemAction::DarkMode),
    ),
    (
        "audio-input",
        "Switch Audio Input",
        "Choose default microphone",
        Devices(Direction::Input),
    ),
    (
        "audio-output",
        "Switch Audio Output",
        "Choose default speakers or headphones",
        Devices(Direction::Output),
    ),
    (
        "volume",
        "Volume Control",
        "Set output volume from 0 to 100%",
        Volume,
    ),
    (
        "processes",
        "Process Killer",
        "Search PID or name; SIGTERM or SIGKILL",
        Processes,
    ),
    (
        "reload-config",
        "Reload Config",
        "Apply AeroCast settings",
        Reload,
    ),
    (
        "open-config",
        "Open Config in $EDITOR",
        "Edit AeroCast settings",
        Edit,
    ),
    (
        "restart",
        "Restart AeroCast",
        "Replace the running daemon",
        Restart,
    ),
    (
        "export-diagnostics",
        "Export Diagnostics",
        "Save AeroCast doctor JSON",
        Export,
    ),
];
pub fn command(id: &str) -> Option<Command> {
    COMMANDS
        .iter()
        .find(|row| row.0 == id)
        .map(|row| row.3.clone())
}
