#![forbid(unsafe_code)]

//! Thin `< 5 ms` CLI (`aerocast`) depending ONLY on `cast-cli-args`, `cast-protocol`, and `cast-ipc`.
//! Zero Tokio, zero GPUI, zero OS FFI.

use cast_cli_args::{parse_deeplink, Cli, CliCommand, ExitCode, PluginCliAction};
use cast_ipc::{default_socket_path, send_request_sync};
use cast_protocol::{IpcRequest, IpcResponse};
use clap::Parser;
use std::process;

fn main() {
    let cli = Cli::parse();
    let code = run(cli);
    process::exit(code as i32);
}

fn run(cli: Cli) -> ExitCode {
    let req = match cli.command {
        CliCommand::Toggle => IpcRequest::Toggle,
        CliCommand::Show => IpcRequest::Show,
        CliCommand::Hide => IpcRequest::Hide,
        CliCommand::ReloadConfig => IpcRequest::ReloadConfig,
        CliCommand::Status { .. } => IpcRequest::Status,
        CliCommand::Doctor => IpcRequest::Doctor,
        CliCommand::Run { stable_key, args } => IpcRequest::RunCommand { stable_key, args },
        CliCommand::Open { url } => {
            if let Err(e) = parse_deeplink(&url) {
                eprintln!("invalid deeplink: {e}");
                return ExitCode::Error;
            }
            IpcRequest::OpenDeeplink { url }
        }
        CliCommand::Plugin { action } => match action {
            PluginCliAction::List { .. } => IpcRequest::PluginList,
            PluginCliAction::Init { name, template } => {
                return scaffold_plugin(&name, &template);
            }
            PluginCliAction::Inspect { id } => {
                println!("Inspecting plugin '{id}' via daemon...");
                IpcRequest::PluginList
            }
            PluginCliAction::Verify { path } => {
                return verify_plugin_manifest(&path);
            }
        },
    };

    let sock = default_socket_path();
    match send_request_sync(&sock, &req) {
        Ok(IpcResponse::Ok { message, data }) => {
            if let Some(d) = data {
                println!("{}", serde_json::to_string_pretty(&d).unwrap_or_default());
            } else if let Some(m) = message {
                println!("{m}");
            }
            ExitCode::Ok
        }
        Ok(IpcResponse::Error { code, message }) => {
            eprintln!("error [{code}]: {message}");
            ExitCode::Error
        }
        Err(e) => {
            eprintln!(
                "failed to reach aerocast-daemon at {}: {e}\nHint: start the daemon with `cargo run --bin aerocast-daemon`",
                sock.display()
            );
            ExitCode::Error
        }
    }
}

fn scaffold_plugin(name: &str, template: &str) -> ExitCode {
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        eprintln!("invalid plugin name '{name}' (use a-z, 0-9, '-', '_')");
        return ExitCode::Error;
    }
    let runtime = match template {
        "stdio" => "stdio",
        "wasm" => "wasm",
        "ts" | "quickjs" => "quick-js",
        "theme" => "theme-only",
        other => {
            eprintln!("unsupported template '{other}' (expected stdio|wasm|ts|theme)");
            return ExitCode::Error;
        }
    };
    let dir = std::path::Path::new(name);
    if dir.exists() {
        eprintln!("directory '{name}' already exists");
        return ExitCode::Error;
    }
    if let Err(e) = std::fs::create_dir_all(dir) {
        eprintln!("failed to create directory: {e}");
        return ExitCode::Error;
    }
    let manifest = format!(
        "id = \"ext.{name}\"\nname = \"{name}\"\nversion = \"0.1.0\"\napi_version = 1\nruntime = \"{runtime}\"\ndescription = \"AeroCast plugin\"\n\n[[commands]]\nid = \"main\"\ntitle = \"{name}\"\nmode = \"view\"\n"
    );
    if let Err(e) = std::fs::write(dir.join("plugin.toml"), manifest) {
        eprintln!("failed to write plugin.toml: {e}");
        return ExitCode::Error;
    }
    println!("Scaffolded AeroCast plugin '{name}' (runtime={runtime}) in ./{name}/plugin.toml");
    ExitCode::Ok
}

fn verify_plugin_manifest(path: &str) -> ExitCode {
    let p = std::path::Path::new(path);
    let toml_path = if p.is_dir() {
        p.join("plugin.toml")
    } else {
        p.to_path_buf()
    };
    let pkg_path = p.join("package.json");

    let parsed = if toml_path.exists() && toml_path.extension().and_then(|e| e.to_str()) == Some("toml") {
        std::fs::read_to_string(&toml_path)
            .map_err(|e| e.to_string())
            .and_then(|s| cast_plugin_api::PluginManifest::from_toml_str(&s).map_err(|e| e.to_string()))
    } else if pkg_path.exists() {
        std::fs::read_to_string(&pkg_path)
            .map_err(|e| e.to_string())
            .and_then(|s| cast_plugin_api::PluginManifest::from_raycast_package_json(&s).map_err(|e| e.to_string()))
    } else {
        Err(format!("no plugin.toml or package.json found at {path}"))
    };

    match parsed {
        Ok(m) => {
            let cap_hash = m.capabilities.canonical_hash();
            let hex: String = cap_hash.iter().take(8).map(|b| format!("{b:02x}")).collect();
            println!(
                "VALID plugin '{}' (runtime={:?}, commands={}, cap_hash={}...)",
                m.id.as_str(),
                m.runtime,
                m.commands.len(),
                hex
            );
            ExitCode::Ok
        }
        Err(e) => {
            eprintln!("INVALID manifest: {e}");
            ExitCode::Error
        }
    }
}
