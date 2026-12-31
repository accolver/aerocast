#![forbid(unsafe_code)]

//! Thin CLI argument definitions, `aerocast://` + `raycast://` deeplink parser, and canonical exit codes.

use clap::{Parser, Subcommand};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use thiserror::Error;
use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitCode {
    Ok = 0,
    FalseOrCancelled = 1,
    Error = 2,
}

#[derive(Debug, Parser)]
#[command(name = "aerocast", version, about = "Fast, pluggable, native GPUI command palette & launcher")]
pub struct Cli {
    /// Override the config path for backup import/export. For the daemon use AEROCAST_CONFIG.
    #[arg(long, global = true)]
    pub config: Option<String>,

    #[command(subcommand)]
    pub command: CliCommand,
}

#[derive(Debug, Subcommand)]
pub enum CliCommand {
    /// Toggle overlay visibility.
    Toggle,
    /// Show the launcher overlay.
    Show,
    /// Hide the launcher overlay.
    Hide,
    /// Open an untrusted `aerocast://` or `raycast://` deeplink (fail-closed confirmation on execution intents).
    Open {
        #[arg(required = true)]
        url: String,
    },
    /// Activate `<plugin-id>:<command-id>` or a configured `hotkey:<chord>`.
    Run {
        stable_key: String,
        /// Extension command argument (key=value). Repeat for multiple arguments.
        #[arg(long = "arg")]
        args: Vec<String>,
    },
    /// Manage plugins, review installed code, approve execution and grant capabilities.
    Plugin {
        #[command(subcommand)]
        action: PluginCliAction,
    },
    /// Export or import encrypted `.aerocast-backup` settings bundles.
    Backup {
        #[command(subcommand)]
        action: BackupCliAction,
    },
    /// Hot-reload `~/.aerocast.toml`.
    ReloadConfig,
    /// Print daemon status.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Run platform & configuration diagnostics.
    Doctor,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum PluginTemplate {
    /// Executable Python 3 JSON-RPC worker.
    Stdio,
    /// JavaScript command using node-compat (alias: ts).
    #[value(alias = "ts")]
    Js,
}

#[derive(Debug, Subcommand)]
pub enum PluginCliAction {
    List {
        #[arg(long)]
        json: bool,
    },
    /// Create a runnable plugin in a new directory.
    Init {
        name: String,
        #[arg(long, value_enum, default_value_t = PluginTemplate::Stdio)]
        template: PluginTemplate,
    },
    Inspect {
        id: String,
    },
    Verify {
        path: String,
    },
    /// Inspect the installed files, permissions and execution digest without running code.
    Review {
        id: String,
        /// Installed package directory, when outside the default location.
        #[arg(long)]
        path: Option<String>,
    },
    /// Pin these exact reviewed contents for isolated execution (Linux Node).
    Approve {
        id: String,
        /// Full BLAKE3 execution digest printed by `plugin review`.
        digest: String,
        /// Installed package directory, as passed to `plugin review`.
        #[arg(long)]
        path: Option<String>,
        /// Trust this package with full user privileges, bypassing OS isolation.
        #[arg(long)]
        unsandboxed: bool,
    },
    /// Withdraw execution approval without changing capability grants or data.
    Unapprove {
        id: String,
    },
    Install {
        path: String,
    },
    Remove {
        id: String,
    },
    /// Grant the declared broker capabilities. Execution approval is separate.
    Grant {
        id: String,
    },
    /// Revoke execution approval and request capability revocation from the daemon.
    Revoke {
        id: String,
    },
    /// Set a manifest password preference using a hidden terminal prompt.
    SetPassword {
        id: String,
        name: String,
    },
    Dev {
        path: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum BackupCliAction {
    /// Export config, snippets, workspaces, and favorites into an encrypted `.aerocast-backup` bundle.
    Export {
        path: String,
    },
    /// Import an encrypted `.aerocast-backup` bundle into local AeroCast settings.
    Import {
        path: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ParsedDeeplink {
    OpenSearch {
        query: Option<String>,
    },
    RunCommand {
        stable_key: String,
        query: Option<String>,
    },
    OAuthCallback {
        state: String,
        code: String,
    },
    ExtensionCommand {
        plugin_id: String,
        command_id: String,
        arguments: BTreeMap<String, String>,
        fallback_text: Option<String>,
        launch_context: Option<String>,
    },
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum DeeplinkError {
    #[error("invalid URL: {0}")]
    InvalidUrl(String),
    #[error("unsupported scheme '{0}', expected 'aerocast' or 'raycast'")]
    InvalidScheme(String),
    #[error("unsupported deeplink host '{0}'")]
    UnknownHost(String),
    #[error("missing required parameter '{0}'")]
    MissingParam(&'static str),
    #[error("invalid deeplink path '{0}'")]
    InvalidPath(String),
    #[error("invalid JSON in parameter '{param}': {message}")]
    InvalidJson { param: &'static str, message: String },
}

fn is_valid_segment(seg: &str) -> bool {
    !seg.is_empty()
        && seg.len() <= 128
        && !seg.starts_with('.')
        && !seg.ends_with('.')
        && !seg.contains("..")
        && !seg.contains(':')
        && !seg.contains('/')
        && !seg.contains('\\')
        && !seg.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn parse_arguments_json(raw: Option<String>) -> Result<BTreeMap<String, String>, DeeplinkError> {
    let Some(raw) = raw else {
        return Ok(BTreeMap::new());
    };
    if raw.trim().is_empty() {
        return Err(DeeplinkError::InvalidJson {
            param: "arguments",
            message: "empty JSON payload".into(),
        });
    }
    let parsed: serde_json::Value =
        serde_json::from_str(&raw).map_err(|e| DeeplinkError::InvalidJson {
            param: "arguments",
            message: e.to_string(),
        })?;
    let Some(obj) = parsed.as_object() else {
        return Err(DeeplinkError::InvalidJson {
            param: "arguments",
            message: "expected a JSON object".into(),
        });
    };
    let mut out = BTreeMap::new();
    for (k, v) in obj {
        if k.starts_with("__") {
            return Err(DeeplinkError::InvalidJson {
                param: "arguments",
                message: "reserved argument name".into(),
            });
        }
        let value = match v {
            serde_json::Value::String(s) => s.clone(),
            serde_json::Value::Number(n) => n.to_string(),
            serde_json::Value::Bool(b) => b.to_string(),
            _ => {
                return Err(DeeplinkError::InvalidJson {
                    param: "arguments",
                    message: format!("argument '{k}' must be a string, number, or boolean"),
                });
            }
        };
        out.insert(k.clone(), value);
    }
    Ok(out)
}

fn parse_context_json(raw: Option<String>) -> Result<Option<String>, DeeplinkError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let _: serde_json::Value =
        serde_json::from_str(&raw).map_err(|e| DeeplinkError::InvalidJson {
            param: "context",
            message: e.to_string(),
        })?;
    Ok(Some(raw))
}

/// Parses an untrusted `aerocast://` or `raycast://` deeplink strictly without executing anything.
pub fn parse_deeplink(raw: &str) -> Result<ParsedDeeplink, DeeplinkError> {
    let url = Url::parse(raw).map_err(|e| DeeplinkError::InvalidUrl(e.to_string()))?;
    let scheme = url.scheme();
    if scheme != "aerocast" && scheme != "raycast" {
        return Err(DeeplinkError::InvalidScheme(scheme.to_string()));
    }
    let host = url.host_str().unwrap_or("");
    let param = |key: &str| {
        url.query_pairs()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.into_owned())
    };
    match (scheme, host) {
        ("aerocast", "extensions") => {
            let segments: Vec<&str> = url
                .path()
                .trim_matches('/')
                .split('/')
                .filter(|s| !s.is_empty())
                .collect();
            if segments.len() != 2 || segments[0].starts_with("builtin.")
                || !is_valid_segment(segments[0]) || !is_valid_segment(segments[1])
            {
                return Err(DeeplinkError::InvalidPath(url.path().to_string()));
            }
            let arguments = parse_arguments_json(param("arguments"))?;
            let launch_context = parse_context_json(param("context"))?;
            let fallback_text = param("fallbackText");
            Ok(ParsedDeeplink::ExtensionCommand {
                plugin_id: segments[0].to_string(),
                command_id: segments[1].to_string(),
                arguments,
                fallback_text,
                launch_context,
            })
        }
        ("raycast", "extensions") => {
            let segments: Vec<&str> = url
                .path()
                .trim_matches('/')
                .split('/')
                .filter(|s| !s.is_empty())
                .collect();
            if segments.len() != 3
                || !is_valid_segment(segments[0])
                || !is_valid_segment(segments[1])
                || !is_valid_segment(segments[2])
            {
                return Err(DeeplinkError::InvalidPath(url.path().to_string()));
            }
            if segments[1].starts_with("builtin.") {
                return Err(DeeplinkError::InvalidPath(url.path().to_string()));
            }
            let arguments = parse_arguments_json(param("arguments"))?;
            let launch_context = parse_context_json(param("context"))?;
            let fallback_text = param("fallbackText");
            Ok(ParsedDeeplink::ExtensionCommand {
                plugin_id: format!("ext.{}", segments[1]),
                command_id: segments[2].to_string(),
                arguments,
                fallback_text,
                launch_context,
            })
        }
        ("aerocast", "search" | "") => Ok(ParsedDeeplink::OpenSearch {
            query: param("q").or_else(|| param("query")),
        }),
        ("aerocast", "run") => {
            let key = url.path().trim_start_matches('/').to_string();
            if key.is_empty() {
                return Err(DeeplinkError::MissingParam("stable_key"));
            }
            Ok(ParsedDeeplink::RunCommand {
                stable_key: key,
                query: param("q"),
            })
        }
        ("aerocast", "oauth") if url.path() == "/callback" => {
            let state = param("state").ok_or(DeeplinkError::MissingParam("state"))?;
            let code = param("code").ok_or(DeeplinkError::MissingParam("code"))?;
            Ok(ParsedDeeplink::OAuthCallback { state, code })
        }
        (_, other) => Err(DeeplinkError::UnknownHost(other.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_reserved_extension_targets_and_internal_arguments() {
        for link in [
            "aerocast://extensions/builtin.system/doctor",
            "aerocast://extensions/ext.demo/run?arguments=%7B%22__launch_context__%22%3A1%7D",
        ] {
            assert!(parse_deeplink(link).is_err(), "{link}");
        }
    }

    #[test]
    fn parses_oauth_callback_and_rejects_bad_scheme() {
        let cb = parse_deeplink("aerocast://oauth/callback?state=abc123&code=xyz").unwrap();
        assert_eq!(
            cb,
            ParsedDeeplink::OAuthCallback {
                state: "abc123".into(),
                code: "xyz".into()
            }
        );
        assert!(matches!(
            parse_deeplink("https://example.com"),
            Err(DeeplinkError::InvalidScheme(_))
        ));
    }

    #[test]
    fn parses_aerocast_and_raycast_extension_deeplinks() {
        let aero = parse_deeplink(
            "aerocast://extensions/ext.github/search-prs?arguments=%7B%22repo%22%3A%22aerocast%22%2C%22limit%22%3A10%7D&context=%7B%22tab%22%3A%22open%22%7D&fallbackText=hello",
        )
        .unwrap();
        assert_eq!(
            aero,
            ParsedDeeplink::ExtensionCommand {
                plugin_id: "ext.github".into(),
                command_id: "search-prs".into(),
                arguments: BTreeMap::from([
                    ("limit".into(), "10".into()),
                    ("repo".into(), "aerocast".into()),
                ]),
                fallback_text: Some("hello".into()),
                launch_context: Some(r#"{"tab":"open"}"#.into()),
            }
        );

        let rc = parse_deeplink(
            "raycast://extensions/raycast/github/my-issues?arguments=%7B%22state%22%3A%22open%22%7D&fallbackText=bug",
        )
        .unwrap();
        assert_eq!(
            rc,
            ParsedDeeplink::ExtensionCommand {
                plugin_id: "ext.github".into(),
                command_id: "my-issues".into(),
                arguments: BTreeMap::from([("state".into(), "open".into())]),
                fallback_text: Some("bug".into()),
                launch_context: None,
            }
        );

        // Existing aerocast://search and aerocast://run remain intact
        assert_eq!(
            parse_deeplink("aerocast://search?q=calc").unwrap(),
            ParsedDeeplink::OpenSearch {
                query: Some("calc".into())
            }
        );
        assert_eq!(
            parse_deeplink("aerocast://run/builtin.clipboard:history?q=foo").unwrap(),
            ParsedDeeplink::RunCommand {
                stable_key: "builtin.clipboard:history".into(),
                query: Some("foo".into()),
            }
        );
    }

    #[test]
    fn rejects_malformed_extension_deeplinks_and_json() {
        // Malformed JSON in arguments
        assert!(matches!(
            parse_deeplink("aerocast://extensions/ext.github/cmd?arguments=%7Bnot-json"),
            Err(DeeplinkError::InvalidJson {
                param: "arguments",
                ..
            })
        ));
        // Non-object JSON in arguments
        assert!(matches!(
            parse_deeplink("aerocast://extensions/ext.github/cmd?arguments=%5B1%2C2%5D"),
            Err(DeeplinkError::InvalidJson {
                param: "arguments",
                ..
            })
        ));
        // Nested object in arguments
        assert!(matches!(
            parse_deeplink(
                "aerocast://extensions/ext.github/cmd?arguments=%7B%22a%22%3A%7B%22b%22%3A1%7D%7D"
            ),
            Err(DeeplinkError::InvalidJson {
                param: "arguments",
                ..
            })
        ));
        // Malformed JSON in context
        assert!(matches!(
            parse_deeplink("raycast://extensions/alice/todo/add?context=%7Bbad"),
            Err(DeeplinkError::InvalidJson {
                param: "context",
                ..
            })
        ));
        // Missing path segments
        assert!(matches!(
            parse_deeplink("aerocast://extensions/ext.github"),
            Err(DeeplinkError::InvalidPath(_))
        ));
        assert!(matches!(
            parse_deeplink("raycast://extensions/alice/onlytwo"),
            Err(DeeplinkError::InvalidPath(_))
        ));
        // Spoofing builtin.* via raycast://extensions
        assert!(matches!(
            parse_deeplink("raycast://extensions/evil/builtin.calc/eval"),
            Err(DeeplinkError::InvalidPath(_))
        ));
        // Unknown raycast host
        assert!(matches!(
            parse_deeplink("raycast://search?q=hi"),
            Err(DeeplinkError::UnknownHost(_))
        ));
    }

    #[test]
    fn password_preference_accepts_only_id_and_name() {
        let args = ["aerocast", "plugin", "set-password", "ext.demo", "color"];
        assert!(Cli::try_parse_from(args).is_ok());
        assert!(Cli::try_parse_from(args.into_iter().chain(["secret"])).is_err());
    }

    #[test]
    fn parses_plugin_and_backup_cli_subcommands() {
        let cli = Cli::try_parse_from(["aerocast", "plugin", "install", "/tmp/my-ext"]).unwrap();
        assert!(matches!(
            cli.command,
            CliCommand::Plugin {
                action: PluginCliAction::Install { .. }
            }
        ));

        let cli = Cli::try_parse_from(["aerocast", "plugin", "grant", "ext.github"]).unwrap();
        assert!(matches!(
            cli.command,
            CliCommand::Plugin {
                action: PluginCliAction::Grant { .. }
            }
        ));

        let cli =
            Cli::try_parse_from(["aerocast", "backup", "export", "/tmp/out.aerocast-backup"])
                .unwrap();
        assert!(matches!(
            cli.command,
            CliCommand::Backup {
                action: BackupCliAction::Export { .. }
            }
        ));

        let cli =
            Cli::try_parse_from(["aerocast", "backup", "import", "/tmp/out.aerocast-backup"])
                .unwrap();
        assert!(matches!(
            cli.command,
            CliCommand::Backup {
                action: BackupCliAction::Import { .. }
            }
        ));
    }
}
