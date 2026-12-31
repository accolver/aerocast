use std::path::{Path, PathBuf};
use std::process::Command;

fn config(home: &Path) -> PathBuf {
    if cfg!(windows) {
        home.join("AppData").join("Roaming")
    } else {
        home.join(".config")
    }
}

pub fn plugins(home: &Path) -> PathBuf {
    config(home).join("aerocast").join("plugins")
}

pub fn data(home: &Path) -> PathBuf {
    if cfg!(windows) {
        home.join("AppData").join("Local")
    } else if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else {
        home.join("data")
    }
}

pub fn plugin_command(home: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_aerocast"));
    command
        .current_dir(home)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("APPDATA", config(home))
        .env("LOCALAPPDATA", data(home))
        .env("XDG_CONFIG_HOME", config(home))
        .env("XDG_DATA_HOME", data(home))
        .env("AEROCAST_SOCKET", home.join("offline.sock"))
        .arg("plugin");
    command
}
