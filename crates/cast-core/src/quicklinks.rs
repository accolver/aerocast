//! Validate quicklink templates before expansion and their final destinations afterward.
use url::Url;

/// Validates and expands a URL quicklink strictly against `[security] allowed-url-schemes`.
pub fn sanitize_quicklink_url(
    template: &str,
    arg_value: &str,
    allowed_schemes: &[String],
) -> Result<String, String> {
    if arg_value == "." || arg_value == ".." {
        return Err("dot path segments are forbidden in quicklink arguments".into());
    }
    let encoded: String = arg_value
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect();

    // Forbid placeholder in scheme, host, or userinfo by validating with a safe sentinel first.
    let probe = template.replace("{argument name=\"query\"}", "aerocast_probe");
    let probe_url = Url::parse(&probe).map_err(|e| format!("invalid URL template: {e}"))?;
    if !allowed_schemes
        .iter()
        .any(|s| s.eq_ignore_ascii_case(probe_url.scheme()))
    {
        return Err(format!("disallowed URL scheme '{}'", probe_url.scheme()));
    }
    if probe_url
        .host_str()
        .is_some_and(|h| h.contains("aerocast_probe"))
        || probe_url.username().contains("aerocast_probe")
        || probe_url
            .password()
            .is_some_and(|p| p.contains("aerocast_probe"))
    {
        return Err("placeholders are forbidden in URL host or credentials".into());
    }

    let final_url_str = template.replace("{argument name=\"query\"}", &encoded);
    let final_url = Url::parse(&final_url_str).map_err(|e| format!("invalid expanded URL: {e}"))?;
    if !allowed_schemes
        .iter()
        .any(|s| s.eq_ignore_ascii_case(final_url.scheme()))
    {
        return Err(format!("disallowed URL scheme '{}'", final_url.scheme()));
    }
    Ok(final_url.to_string())
}

/// 2-Stage Local Path Quicklink sanitizer (TDD §5.1):
/// Rejects `..`, control bytes, UNC/NT-device prefixes (`\\`, `//`, `\??\`, `\\?\`, `\\.\`),
/// drive-relative paths (`C:foo`), NTFS ADS colons, and Windows reserved device names.
pub fn sanitize_quicklink_path(template: &str, arg_value: Option<&str>) -> Result<String, String> {
    // Stage 1: Validate static base template
    let base = template.replace("{argument name=\"query\"}", "placeholder");
    if base.bytes().any(|b| b < 0x20 || b == 0x7F) {
        return Err("path template contains control characters".into());
    }
    if base.starts_with("\\\\")
        || base.starts_with("//")
        || base.starts_with(r"\??\")
        || base.starts_with(r"\\?\")
        || base.starts_with(r"\\.\")
    {
        return Err("UNC and NT device paths are forbidden".into());
    }
    for (idx, ch) in base.char_indices() {
        if ch == ':' {
            // Only allow Windows drive letter at index 1 followed by `\` or `/`
            let bytes = base.as_bytes();
            let valid_drive = idx == 1
                && bytes[0].is_ascii_alphabetic()
                && bytes.get(2).is_some_and(|&b| b == b'\\' || b == b'/');
            if !valid_drive {
                return Err("drive-relative paths and NTFS ADS colons are forbidden".into());
            }
        }
    }
    for seg in base.split(['/', '\\']) {
        if seg == ".." {
            return Err("path traversal '..' is forbidden".into());
        }
    }

    // Stage 2: Validate substituted placeholder value strictly
    let val = arg_value.unwrap_or_default();
    if val.bytes().any(|b| b < 0x20 || b == 0x7F) {
        return Err("placeholder contains control characters".into());
    }
    if val.starts_with('/') || val.starts_with('\\') || val.contains(':') {
        return Err("placeholder cannot start with path separator or contain ':'".into());
    }
    const RESERVED: &[&str] = &[
        "CON", "NUL", "AUX", "PRN", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    for seg in val.split(['/', '\\']) {
        if seg == ".." {
            return Err("placeholder path traversal '..' is forbidden".into());
        }
        let stem = seg.split('.').next().unwrap_or(seg).to_ascii_uppercase();
        if RESERVED.contains(&stem.as_str()) {
            return Err(format!("Windows reserved device name '{seg}' is forbidden"));
        }
    }

    let expanded = match arg_value {
        Some(_) => template.replace("{argument name=\"query\"}", val),
        None => template.to_owned(),
    };
    // Stage 3: Re-validate final substituted path to block post-substitution `..`, `//`, leading `-`, or reserved names!
    if expanded.starts_with('-') {
        return Err("expanded path cannot start with '-'".into());
    }
    if expanded.starts_with("\\\\")
        || expanded.starts_with("//")
        || expanded.starts_with(r"\??\")
        || expanded.starts_with(r"\\?\")
        || expanded.starts_with(r"\\.\")
    {
        return Err("expanded UNC/NT device paths are forbidden".into());
    }
    for seg in expanded.split(['/', '\\']) {
        if seg.trim_end_matches(' ') == ".." {
            return Err("expanded path traversal '..' is forbidden".into());
        }
        let trimmed = seg.trim_end_matches([' ', '.']);
        let stem = trimmed
            .split('.')
            .next()
            .unwrap_or(trimmed)
            .trim_end()
            .to_ascii_uppercase();
        if RESERVED.contains(&stem.as_str()) {
            return Err(format!("Windows reserved device name '{seg}' is forbidden"));
        }
    }

    Ok(expanded)
}
