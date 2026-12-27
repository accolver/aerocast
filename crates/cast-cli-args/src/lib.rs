#![forbid(unsafe_code)]

//! Thin CLI argument definitions, `aerocast://` deeplink parser, and canonical exit codes.

use clap::{Parser, Subcommand};
use serde::{Deserialize, Serialize};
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
    /// Override path to `~/.aerocast.toml`.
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
    /// Open an untrusted `aerocast://` deeplink (fail-closed confirmation on execution intents).
    Open {
        #[arg(required = true)]
        url: String,
    },
    /// Execute a command by canonical `<plugin-id>:<command-id>` key.
    Run {
        stable_key: String,
        #[arg(long = "arg")]
        args: Vec<String>,
    },
    /// Manage plugins (list, inspect, verify).
    Plugin {
        #[command(subcommand)]
        action: PluginCliAction,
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

#[derive(Debug, Subcommand)]
pub enum PluginCliAction {
    List {
        #[arg(long)]
        json: bool,
    },
    Init {
        name: String,
        #[arg(long, default_value = "stdio")]
        template: String,
    },
    Inspect {
        id: String,
    },
    Verify {
        path: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ParsedDeeplink {
    OpenSearch { query: Option<String> },
    RunCommand { stable_key: String, query: Option<String> },
    OAuthCallback { state: String, code: String },
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum DeeplinkError {
    #[error("invalid URL: {0}")]
    InvalidUrl(String),
    #[error("unsupported scheme '{0}', expected 'aerocast'")]
    InvalidScheme(String),
    #[error("unsupported deeplink host '{0}'")]
    UnknownHost(String),
    #[error("missing required parameter '{0}'")]
    MissingParam(&'static str),
}

/// Parses an untrusted `aerocast://` deeplink strictly without executing anything.
pub fn parse_deeplink(raw: &str) -> Result<ParsedDeeplink, DeeplinkError> {
    let url = Url::parse(raw).map_err(|e| DeeplinkError::InvalidUrl(e.to_string()))?;
    if url.scheme() != "aerocast" {
        return Err(DeeplinkError::InvalidScheme(url.scheme().to_string()));
    }
    let host = url.host_str().unwrap_or("");
    let param = |key: &str| {
        url.query_pairs()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.into_owned())
    };
    match host {
        "search" | "" => Ok(ParsedDeeplink::OpenSearch {
            query: param("q").or_else(|| param("query")),
        }),
        "run" => {
            let key = url.path().trim_start_matches('/').to_string();
            if key.is_empty() {
                return Err(DeeplinkError::MissingParam("stable_key"));
            }
            Ok(ParsedDeeplink::RunCommand {
                stable_key: key,
                query: param("q"),
            })
        }
        "oauth" if url.path() == "/callback" => {
            let state = param("state").ok_or(DeeplinkError::MissingParam("state"))?;
            let code = param("code").ok_or(DeeplinkError::MissingParam("code"))?;
            Ok(ParsedDeeplink::OAuthCallback { state, code })
        }
        other => Err(DeeplinkError::UnknownHost(other.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
