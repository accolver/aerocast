#![forbid(unsafe_code)]

//! Pure `@raycast.schemaVersion 1` script metadata parser, RFC 3986 percent-encoder,
//! `SecretString` redactor, and zero-shell `ScriptLaunchSpec` builder (`I5`).

use serde::{Deserialize, Serialize};
use std::fmt;
use thiserror::Error;
use zeroize::{Zeroize, ZeroizeOnDrop};
mod argv;
pub use argv::*;

/// Local-only edit events; never serialized into a UI intent or RPC.
pub enum Edit {
    Insert(SecretString),
    Backspace,
    Next,
    Previous,
    Left,
    Right,
    Submit,
    Cancel,
}

/// Password/secret wrapper that redacts Debug output and zeroizes on drop (`I5`).
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct SecretString(String);

impl SecretString {
    pub fn new(s: String) -> Self {
        Self(s)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn append(&mut self, text: &str) -> Result<(), &'static str> {
        if self.0.len().saturating_add(text.len()) > 8192 {
            self.0.zeroize();
            return Err("Over 8192 bytes. Field cleared; press Backspace to retry.");
        }
        self.0.push_str(text);
        Ok(())
    }

    pub fn backspace(&mut self) {
        self.0.pop();
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScriptMode {
    FullOutput,
    Compact,
    Silent,
    Inline,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptArgument {
    #[serde(default)]
    pub index: u8,
    #[serde(rename = "type")]
    pub arg_type: String,
    #[serde(default)]
    pub placeholder: String,
    #[serde(default)]
    pub optional: bool,
    #[serde(default, rename = "percentEncoded")]
    pub percent_encoded: bool,
    #[serde(default)]
    pub data: Vec<Choice>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub title: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptMetadata {
    pub schema_version: u32,
    pub title: String,
    pub mode: ScriptMode,
    pub package_name: Option<String>,
    pub author: Option<String>,
    pub author_url: Option<String>,
    pub icon: Option<String>,
    pub icon_dark: Option<String>,
    pub current_directory_path: Option<String>,
    pub description: Option<String>,
    pub needs_confirmation: bool,
    pub refresh_time_secs: Option<u64>,
    pub arguments: Vec<ScriptArgument>,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ScriptParseError {
    #[error("invalid or duplicate metadata")]
    InvalidMetadata,
    #[error("missing @raycast.schemaVersion 1 header")]
    MissingSchemaVersion,
    #[error("missing required @raycast.{0}")]
    MissingField(&'static str),
    #[error("invalid @raycast.mode '{0}'")]
    InvalidMode(String),
    #[error("needsConfirmation is forbidden on inline scripts")]
    ConfirmationOnInline,
    #[error("inline scripts cannot declare arguments")]
    ArgumentsOnInline,
    #[error("invalid refreshTime '{0}' (minimum 10s)")]
    InvalidRefreshTime(String),
    #[error("invalid argument JSON: {0}")]
    InvalidArgument(String),
}

pub fn parse_script_header(source: &str) -> Result<ScriptMetadata, ScriptParseError> {
    let mut schema_version = None;
    let mut title = None;
    let mut mode = None;
    let mut package_name = None;
    let mut description = None;
    let mut needs_confirmation = false;
    let mut refresh_time_secs = None;
    let mut arguments = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    let (mut author, mut author_url, mut icon, mut icon_dark, mut current_directory_path) =
        (None, None, None, None, None);

    for (index, line) in source.lines().enumerate() {
        let trimmed = line.trim_start_matches('\u{feff}').trim();
        if index >= 256 || line.len() > 65536 {
            return Err(ScriptParseError::InvalidMetadata);
        }
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("@echo off") {
            continue;
        }
        let rest = trimmed
            .strip_prefix('#')
            .or_else(|| trimmed.strip_prefix("//"))
            .or_else(|| trimmed.strip_prefix("--"))
            .or_else(|| trimmed.strip_prefix("::"))
            .or_else(|| {
                trimmed
                    .get(..4)
                    .filter(|p| p.eq_ignore_ascii_case("REM "))
                    .map(|_| &trimmed[4..])
            })
            .map(str::trim);
        let Some(comment) = rest else { break };
        let Some(tag) = comment.strip_prefix("@raycast.") else {
            continue;
        };
        let (key, value) = tag
            .split_once(char::is_whitespace)
            .ok_or(ScriptParseError::InvalidMetadata)?;
        let val = value.trim();
        if !seen.insert(key) || val.is_empty() || val.contains('\0') {
            return Err(ScriptParseError::InvalidMetadata);
        }
        match key {
            "schemaVersion" => {
                if val == "1" {
                    schema_version = Some(1);
                }
            }
            "title" => title = Some(val.to_string()),
            "mode" => {
                mode = Some(match val {
                    "fullOutput" => ScriptMode::FullOutput,
                    "compact" => ScriptMode::Compact,
                    "silent" => ScriptMode::Silent,
                    "inline" => ScriptMode::Inline,
                    other => return Err(ScriptParseError::InvalidMode(other.to_string())),
                });
            }
            "packageName" => package_name = Some(val.to_string()),
            "description" => description = Some(val.to_string()),
            "author" => author = Some(val.into()),
            "authorURL" => author_url = Some(val.into()),
            "icon" => icon = Some(val.into()),
            "iconDark" => icon_dark = Some(val.into()),
            "currentDirectoryPath" => current_directory_path = Some(val.into()),
            "needsConfirmation" => {
                needs_confirmation = val.parse().map_err(|_| ScriptParseError::InvalidMetadata)?
            }
            "refreshTime" => {
                let secs = parse_refresh_time(val)
                    .ok_or_else(|| ScriptParseError::InvalidRefreshTime(val.to_string()))?;
                if secs < 10 {
                    return Err(ScriptParseError::InvalidRefreshTime(val.to_string()));
                }
                refresh_time_secs = Some(secs);
            }
            "argument1" | "argument2" | "argument3" => {
                let idx = key.as_bytes()[8] - b'0';
                let mut parsed: ScriptArgument = serde_json::from_str(val)
                    .map_err(|e| ScriptParseError::InvalidArgument(e.to_string()))?;
                parsed.index = idx;
                match parsed.arg_type.as_str() {
                    "text" | "password" if parsed.data.is_empty() => {}
                    "dropdown"
                        if !parsed.data.is_empty()
                            && parsed.data.iter().all(|c| {
                                !c.title.is_empty()
                                    && !c.value.is_empty()
                                    && !c.value.contains('\0')
                            }) => {}
                    _ => return Err(ScriptParseError::InvalidMetadata),
                }
                arguments.push(parsed);
            }
            _ if key.starts_with("argument") => return Err(ScriptParseError::InvalidMetadata),
            _ => {}
        }
    }

    let schema_version = schema_version.ok_or(ScriptParseError::MissingSchemaVersion)?;
    let title = title.ok_or(ScriptParseError::MissingField("title"))?;
    let mode = mode.ok_or(ScriptParseError::MissingField("mode"))?;

    if mode == ScriptMode::Inline && needs_confirmation {
        return Err(ScriptParseError::ConfirmationOnInline);
    }
    if mode == ScriptMode::Inline && !arguments.is_empty() {
        return Err(ScriptParseError::ArgumentsOnInline);
    }

    arguments.sort_by_key(|a| a.index);
    if arguments
        .iter()
        .enumerate()
        .any(|(i, a)| a.index as usize != i + 1)
        || (refresh_time_secs.is_some() && mode != ScriptMode::Inline)
    {
        return Err(ScriptParseError::InvalidMetadata);
    }
    Ok(ScriptMetadata {
        author,
        author_url,
        icon,
        icon_dark,
        current_directory_path,
        schema_version,
        title,
        mode,
        package_name,
        description,
        needs_confirmation,
        refresh_time_secs,
        arguments,
    })
}

fn parse_refresh_time(s: &str) -> Option<u64> {
    if s.len() < 2 || !s.is_ascii() || !s[..s.len() - 1].bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (num, unit) = s.split_at(s.len() - 1);
    let n: u64 = num.parse().ok()?;
    let mult = match unit {
        "s" => 1,
        "m" => 60,
        "h" => 3600,
        "d" => 86400,
        _ => return None,
    };
    n.checked_mul(mult)
}

/// Strict RFC 3986 percent-encoding for `percentEncoded` arguments & quicklink query params.
pub fn percent_encode_rfc3986(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_script_and_rejects_inline_confirmation() {
        let src = r#"#!/usr/bin/env bash
# @raycast.schemaVersion 1
# @raycast.title Hello World
# @raycast.mode compact
# @raycast.argument1 { "type": "text", "placeholder": "Name", "percentEncoded": true }
echo "hi $1"
"#;
        let meta = parse_script_header(src).unwrap();
        assert_eq!(meta.title, "Hello World");
        assert_eq!(meta.mode, ScriptMode::Compact);
        assert_eq!(meta.arguments.len(), 1);
        assert_eq!(percent_encode_rfc3986("a b/c"), "a%20b%2Fc");

        let bad = "# @raycast.schemaVersion 1\n# @raycast.title Bad\n# @raycast.mode inline\n# @raycast.needsConfirmation true\n";
        assert_eq!(
            parse_script_header(bad),
            Err(ScriptParseError::ConfirmationOnInline)
        );
    }

    #[test]
    fn secret_string_redacts_debug() {
        let s = SecretString::new("super-secret".into());
        assert_eq!(format!("{s:?}"), "[REDACTED]");
    }
}
