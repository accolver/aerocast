//! Local vCard (RFC 6350 / 3.0 & 4.0) contact search with strict file and URI validation.
use super::*;
use cast_platform::MAX_SEARCH_QUERY_BYTES;
use cast_plugin_api::{PreferenceKind, PreferenceSpec};
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Component, Path};
use std::sync::Mutex;

const ID: &str = "builtin.contacts";
const TITLE: &str = "Search Contacts";
const PLACEHOLDER: &str = "Search contacts by name, email, phone or company…";
const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_CONTACTS: usize = 5_000;
const MAX_FILES_PER_DIR: usize = 512;
const MAX_CACHE_ENTRIES: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Contact {
    pub name: String,
    pub org: Option<String>,
    pub title: Option<String>,
    pub emails: Vec<String>,
    pub phones: Vec<String>,
    pub addresses: Vec<String>,
    pub note: Option<String>,
    pub birthday: Option<String>,
}

#[derive(Clone, PartialEq, Eq)]
struct FileStamp {
    modified: Option<std::time::SystemTime>,
    len: u64,
    ino: u64,
}

fn file_stamp(meta: &fs::Metadata) -> FileStamp {
    #[cfg(unix)]
    let ino = {
        use std::os::unix::fs::MetadataExt;
        meta.ino()
    };
    #[cfg(not(unix))]
    let ino = 0;
    FileStamp {
        modified: meta.modified().ok(),
        len: meta.len(),
        ino,
    }
}

struct CachedVCard {
    stamp: FileStamp,
    contacts: Arc<Vec<Contact>>,
}

struct Contacts {
    sources: Vec<PathBuf>,
    explicit_sources: bool,
    backend: Arc<dyn PlatformBackend>,
    cache: Mutex<HashMap<PathBuf, CachedVCard>>,
}

pub(super) fn plugin(
    config: &AeroCastConfig,
    backend: Arc<dyn PlatformBackend>,
) -> Box<dyn BuiltinPlugin> {
    let raw_sources = config
        .plugin_overrides
        .get(ID)
        .and_then(|o| o.preferences.get("sources"))
        .map_or("", String::as_str);
    let parsed = parse_sources(raw_sources);
    let (sources, explicit_sources) = if parsed.is_empty() {
        (default_sources(), false)
    } else {
        (parsed, true)
    };
    Box::new(Contacts {
        sources,
        explicit_sources,
        backend,
        cache: Mutex::default(),
    })
}

fn expand_home(raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/")
        && !rest.starts_with('/')
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    if raw == "~"
        && let Some(home) = dirs::home_dir()
    {
        return home;
    }
    PathBuf::from(raw)
}

fn parse_sources(raw: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for segment in raw.split([',', '\n', '\r']) {
        for piece in split_colon_paths(segment) {
            let trimmed = piece.trim();
            if !trimmed.is_empty() {
                out.push(expand_home(trimmed));
            }
        }
    }
    out
}

/// Split colon-separated paths while preserving Windows drive prefixes like `C:\...`.
fn split_colon_paths(segment: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let bytes = segment.as_bytes();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b':' {
            let is_drive = i == start + 1
                && bytes[start].is_ascii_alphabetic()
                && bytes.get(i + 1).is_some_and(|&b| b == b'\\' || b == b'/');
            if !is_drive {
                parts.push(&segment[start..i]);
                start = i + 1;
            }
        }
        i += 1;
    }
    parts.push(&segment[start..]);
    parts
}

fn default_sources() -> Vec<PathBuf> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    let mut sources = vec![home.join(".local/share/aerocast/contacts")];
    let contacts_dir = home.join("Contacts");
    if contacts_dir
        .symlink_metadata()
        .is_ok_and(|meta| meta.is_dir())
    {
        sources.push(contacts_dir);
    }
    sources
}

fn root_command() -> CatalogEntry {
    CatalogEntry {
        plugin_id: PluginId::new(ID),
        stable_key: StableCommandKey::new(ID, "search"),
        title: TITLE.into(),
        subtitle: Some("Search local vCard contacts".into()),
        keywords: vec![
            "people".into(),
            "email".into(),
            "phone".into(),
            "address".into(),
            "vcard".into(),
        ],
        category: "Command".into(),
        priority: 10,
        icon: IconSpec::Symbol("person".into()),
        actions: vec![ActionNode {
            id: ActionId("search".into()),
            title: TITLE.into(),
            shortcut: Some("Enter".into()),
            destructive: false,
            section: None,
        }],
        payload: BTreeMap::new(),
    }
}

/// Unfold RFC 6350 / RFC 2426 continuation lines (`\r\n ` / `\n ` / `\t`).
fn unfold_lines(src: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for raw_line in src.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if (line.starts_with(' ') || line.starts_with('\t'))
            && let Some(prev) = lines.last_mut()
        {
            prev.push_str(&line[1..]);
        } else {
            lines.push(line.to_owned());
        }
    }
    lines
}

/// Split a content line into `(property_and_params, value)` at the first unquoted `:`.
fn split_content_line(line: &str) -> Option<(&str, &str)> {
    let mut in_quotes = false;
    for (idx, ch) in line.char_indices() {
        match ch {
            '"' => in_quotes = !in_quotes,
            ':' if !in_quotes => return Some((&line[..idx], &line[idx + 1..])),
            _ => {}
        }
    }
    None
}

/// Extract canonical uppercase property name, stripping optional `group.` and `;PARAM=...`.
fn property_name(left: &str) -> String {
    let prop = left.split(';').next().unwrap_or(left).trim();
    let base = prop.rsplit('.').next().unwrap_or(prop).trim();
    base.to_ascii_uppercase()
}

/// Unescape vCard 3.0 & 4.0 backslash escape sequences (`\,`, `\;`, `\n`, `\N`, `\\`, `\:`).
fn unescape_vcard(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('n' | 'N') => out.push('\n'),
                Some(',') => out.push(','),
                Some(';') => out.push(';'),
                Some('\\') => out.push('\\'),
                Some(':') => out.push(':'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Split on unescaped occurrences of `delim`, then unescape each component.
fn split_unescaped(raw: &str, delim: char) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut escaped = false;
    for ch in raw.chars() {
        if escaped {
            match ch {
                'n' | 'N' => current.push('\n'),
                ',' => current.push(','),
                ';' => current.push(';'),
                '\\' => current.push('\\'),
                ':' => current.push(':'),
                other => current.push(other),
            }
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == delim {
            parts.push(std::mem::take(&mut current));
        } else {
            current.push(ch);
        }
    }
    if escaped {
        current.push('\\');
    }
    parts.push(current);
    parts
}

fn push_unique(list: &mut Vec<String>, value: String) {
    if !value.is_empty() && !list.iter().any(|existing| existing == &value) {
        list.push(value);
    }
}

#[test]
fn audit_unicode_uri_prefix() {
    assert_eq!(strip_uri_prefix("abcé", "tel:"), "abcé");
}

fn strip_uri_prefix<'a>(raw: &'a str, prefix: &str) -> &'a str {
    if raw
        .get(..prefix.len())
        .is_some_and(|s| s.eq_ignore_ascii_case(prefix))
    {
        raw[prefix.len()..].trim()
    } else {
        raw.trim()
    }
}

fn format_structured_name(value: &str) -> String {
    // N:Family;Given;Additional;Prefix;Suffix
    let parts = split_unescaped(value, ';');
    let get = |idx: usize| parts.get(idx).map_or("", |s| s.trim());
    let ordered = [get(3), get(1), get(2), get(0), get(4)];
    ordered
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn format_address(value: &str) -> String {
    // ADR:PO Box;Extended;Street;Locality;Region;Postal Code;Country
    let parts = split_unescaped(value, ';');
    let cleaned: Vec<String> = parts
        .into_iter()
        .map(|part| {
            part.lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .collect::<Vec<_>>()
                .join(", ")
        })
        .filter(|part| !part.is_empty())
        .collect();
    cleaned.join(", ")
}

fn format_birthday(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() == 8 && trimmed.bytes().all(|b| b.is_ascii_digit()) {
        format!("{}-{}-{}", &trimmed[0..4], &trimmed[4..6], &trimmed[6..8])
    } else {
        trimmed.to_owned()
    }
}

/// Parse RFC 6350 / vCard 3.0 & 4.0 text into contacts (bounded to `MAX_CONTACTS`).
pub(crate) fn parse_vcards(src: &str) -> Vec<Contact> {
    let mut contacts = Vec::new();
    let mut active: Option<(Contact, Option<String>)> = None;

    for line in unfold_lines(src) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some((left, value)) = split_content_line(&line) else {
            continue;
        };
        let prop = property_name(left);
        match prop.as_str() {
            "BEGIN" if value.trim().eq_ignore_ascii_case("VCARD") => {
                active = Some((Contact::default(), None));
            }
            "END" if value.trim().eq_ignore_ascii_case("VCARD") => {
                if let Some((mut contact, n_fallback)) = active.take() {
                    if contact.name.is_empty() {
                        if let Some(fallback) = n_fallback.filter(|s| !s.is_empty()) {
                            contact.name = fallback;
                        } else if let Some(org) = contact.org.clone() {
                            contact.name = org;
                        } else if let Some(email) = contact.emails.first().cloned() {
                            contact.name = email;
                        } else if let Some(phone) = contact.phones.first().cloned() {
                            contact.name = phone;
                        }
                    }
                    if !contact.name.is_empty() {
                        contacts.push(contact);
                        if contacts.len() >= MAX_CONTACTS {
                            break;
                        }
                    }
                }
            }
            _ => {
                let Some((contact, n_fallback)) = active.as_mut() else {
                    continue;
                };
                match prop.as_str() {
                    "FN" => {
                        let cleaned = unescape_vcard(value).trim().to_owned();
                        if !cleaned.is_empty() {
                            contact.name = cleaned;
                        }
                    }
                    "N" => {
                        let formatted = format_structured_name(value);
                        if !formatted.is_empty() {
                            *n_fallback = Some(formatted);
                        }
                    }
                    "ORG" => {
                        let parts: Vec<String> = split_unescaped(value, ';')
                            .into_iter()
                            .map(|p| p.trim().to_owned())
                            .filter(|p| !p.is_empty())
                            .collect();
                        if !parts.is_empty() {
                            contact.org = Some(parts.join(", "));
                        }
                    }
                    "TITLE" => {
                        let cleaned = unescape_vcard(value).trim().to_owned();
                        if !cleaned.is_empty() {
                            contact.title = Some(cleaned);
                        }
                    }
                    "EMAIL" => {
                        let unescaped = unescape_vcard(value);
                        let cleaned = strip_uri_prefix(&unescaped, "mailto:").to_owned();
                        push_unique(&mut contact.emails, cleaned);
                    }
                    "TEL" => {
                        let unescaped = unescape_vcard(value);
                        let cleaned = strip_uri_prefix(&unescaped, "tel:").to_owned();
                        push_unique(&mut contact.phones, cleaned);
                    }
                    "ADR" => {
                        let formatted = format_address(value);
                        push_unique(&mut contact.addresses, formatted);
                    }
                    "NOTE" => {
                        let cleaned = unescape_vcard(value).trim().to_owned();
                        if !cleaned.is_empty() {
                            match &mut contact.note {
                                Some(existing) => {
                                    existing.push('\n');
                                    existing.push_str(&cleaned);
                                }
                                None => contact.note = Some(cleaned),
                            }
                        }
                    }
                    "BDAY" => {
                        let unescaped = unescape_vcard(value);
                        let formatted = format_birthday(&unescaped);
                        if !formatted.is_empty() {
                            contact.birthday = Some(formatted);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    contacts
}

fn validate_email(raw: &str) -> Option<&str> {
    let email = raw.trim();
    if email.is_empty()
        || email.len() > 320
        || email.chars().any(|c| {
            c.is_control()
                || c.is_whitespace()
                || matches!(
                    c,
                    '?' | '#' | '&' | '<' | '>' | '"' | '\'' | '\\' | '/' | '%' | ',' | ';' | ':'
                )
        })
    {
        return None;
    }
    let (local, domain) = email.split_once('@')?;
    if local.is_empty()
        || domain.is_empty()
        || domain.contains('@')
        || domain.starts_with('.')
        || domain.ends_with('.')
        || !domain.contains('.')
    {
        return None;
    }
    Some(email)
}

fn validate_tel(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 40 {
        return None;
    }
    let mut has_digit = false;
    for (idx, b) in trimmed.bytes().enumerate() {
        match b {
            b'0'..=b'9' => has_digit = true,
            b'+' if idx == 0 => {}
            b'-' | b' ' => {}
            _ => return None,
        }
    }
    has_digit.then(|| trimmed.to_owned())
}

fn normalize_tel_for_uri(raw: &str) -> Option<String> {
    let mut cleaned = String::with_capacity(raw.len());
    let mut prev_space = false;
    for ch in raw.trim().chars() {
        match ch {
            '0'..='9' | '-' => {
                cleaned.push(ch);
                prev_space = false;
            }
            '+' if cleaned.is_empty() => {
                cleaned.push('+');
                prev_space = false;
            }
            ' ' | '(' | ')' | '.' => {
                if !cleaned.is_empty() && !prev_space {
                    cleaned.push(' ');
                    prev_space = true;
                }
            }
            _ => return None,
        }
    }
    validate_tel(cleaned.trim())
}

fn is_vcf_filename(name: &str) -> bool {
    !name.starts_with('.')
        && name.len() > 4
        && name
            .as_bytes()
            .last_chunk::<4>()
            .is_some_and(|tail| tail.eq_ignore_ascii_case(b".vcf"))
}

fn is_safe_path(path: &Path) -> bool {
    path.is_absolute() && !path.components().any(|c| c == Component::ParentDir)
}

fn open_regular_file(path: &Path) -> Result<fs::File, &'static str> {
    if !is_safe_path(path) {
        return Err("Contact path must be absolute without parent traversal");
    }
    #[cfg(unix)]
    let file = {
        use rustix::fs::{Mode, OFlags, open};
        fs::File::from(
            open(
                path,
                OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|_| "Cannot open contact file")?,
        )
    };
    #[cfg(not(unix))]
    let file = {
        if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
            return Err("Cannot open contact file");
        }
        fs::File::open(path).map_err(|_| "Cannot open contact file")?
    };
    let meta = file.metadata().map_err(|_| "Cannot stat contact file")?;
    if !meta.is_file() {
        return Err("Contact source is not a regular file");
    }
    Ok(file)
}

fn contact_initials(name: &str) -> String {
    let mut chars = name
        .split_whitespace()
        .filter_map(|w| w.chars().find(|c| c.is_alphanumeric()));
    let mut badge = String::new();
    if let Some(first) = chars.next() {
        badge.extend(first.to_uppercase());
    }
    if let Some(second) = chars.next() {
        badge.extend(second.to_uppercase());
    }
    if badge.is_empty() { "CT".into() } else { badge }
}

fn contact_card_markdown(contact: &Contact) -> String {
    let mut md = format!("# {}\n", contact.name);
    match (&contact.title, &contact.org) {
        (Some(title), Some(org)) => md.push_str(&format!("\n*{title}* — **{org}**\n")),
        (Some(title), None) => md.push_str(&format!("\n*{title}*\n")),
        (None, Some(org)) => md.push_str(&format!("\n**{org}**\n")),
        (None, None) => {}
    }
    if !contact.emails.is_empty() {
        md.push_str("\n## Email\n");
        for email in &contact.emails {
            md.push_str(&format!("- {email}\n"));
        }
    }
    if !contact.phones.is_empty() {
        md.push_str("\n## Phone\n");
        for phone in &contact.phones {
            md.push_str(&format!("- {phone}\n"));
        }
    }
    if !contact.addresses.is_empty() {
        md.push_str("\n## Address\n");
        for addr in &contact.addresses {
            md.push_str(&format!("- {addr}\n"));
        }
    }
    if let Some(bday) = &contact.birthday {
        md.push_str(&format!("\n## Birthday\n{bday}\n"));
    }
    if let Some(note) = &contact.note {
        md.push_str(&format!("\n## Notes\n{note}\n"));
    }
    md
}

fn contact_entry(contact: &Contact) -> CatalogEntry {
    let mut subtitle_parts = Vec::new();
    if let Some(org) = &contact.org {
        subtitle_parts.push(org.as_str());
    } else if let Some(title) = &contact.title {
        subtitle_parts.push(title.as_str());
    }
    if let Some(email) = contact.emails.first() {
        subtitle_parts.push(email.as_str());
    }
    if let Some(phone) = contact.phones.first() {
        subtitle_parts.push(phone.as_str());
    }
    let subtitle = if subtitle_parts.is_empty() {
        contact.addresses.first().cloned()
    } else {
        Some(subtitle_parts.join(" · "))
    };

    let mut payload = BTreeMap::new();
    payload.insert("name".into(), contact.name.clone());
    if let Some(org) = &contact.org {
        payload.insert("org".into(), org.clone());
    }
    if let Some(title) = &contact.title {
        payload.insert("title".into(), title.clone());
    }
    if let Some(email) = contact.emails.first() {
        payload.insert("email".into(), email.clone());
    }
    if let Some(phone) = contact.phones.first() {
        payload.insert("phone".into(), phone.clone());
        if let Some(tel) = normalize_tel_for_uri(phone) {
            payload.insert("tel".into(), tel);
        }
    }
    if let Some(address) = contact.addresses.first() {
        payload.insert("address".into(), address.clone());
    }
    if let Some(birthday) = &contact.birthday {
        payload.insert("birthday".into(), birthday.clone());
    }
    payload.insert("card".into(), contact_card_markdown(contact));

    for (field, values) in [
        ("email", &contact.emails),
        ("phone", &contact.phones),
        ("address", &contact.addresses),
    ] {
        for (i, value) in values.iter().take(5).enumerate().skip(1) {
            payload.insert(format!("{field}:{i}"), value.clone());
        }
    }
    let actions = contact_actions(&payload, true);

    CatalogEntry {
        plugin_id: PluginId::new(ID),
        stable_key: StableCommandKey::new(ID, "search"),
        title: contact.name.clone(),
        subtitle,
        keywords: Vec::new(),
        category: "Contact".into(),
        priority: 10,
        icon: IconSpec::Badge {
            text: contact_initials(&contact.name),
            accent: "#0EA5E9".into(),
        },
        actions,
        payload,
    }
}

fn contact_actions(payload: &BTreeMap<String, String>, preview: bool) -> Vec<ActionNode> {
    let mut actions = Vec::new();
    let mut add = |id: String, title: String| {
        let idx = actions.len();
        actions.push(ActionNode {
            id: ActionId(id),
            title,
            shortcut: ["Enter", "Mod+Enter"].get(idx).map(|s| (*s).into()),
            destructive: false,
            section: (idx >= 3).then(|| "More".into()),
        });
    };
    for i in 0..5 {
        let suffix = if i == 0 {
            String::new()
        } else {
            format!(":{i}")
        };
        for (field, label) in [
            ("email", "Email"),
            ("phone", "Phone"),
            ("address", "Address"),
        ] {
            let Some(value) = payload.get(&format!("{field}{suffix}")) else {
                continue;
            };
            let detail = if i == 0 {
                String::new()
            } else {
                format!(
                    ": {}",
                    cast_core::sanitize_bidi_and_controls(value)
                        .chars()
                        .take(64)
                        .collect::<String>()
                )
            };
            add(
                format!("copy-{field}{suffix}"),
                format!("Copy {label}{detail}"),
            );
            if i == 0 {
                continue;
            }
            if field == "email" && validate_email(value).is_some() {
                add(format!("email{suffix}"), format!("Send Email{detail}"));
            } else if field == "phone" && normalize_tel_for_uri(value).is_some() {
                add(format!("call{suffix}"), format!("Call{detail}"));
            }
        }
        if i == 0 {
            if preview {
                add("preview".into(), "View Contact Card".into());
            } else {
                add("copy".into(), "Copy Contact Card".into());
            }
            if payload
                .get("email")
                .and_then(|v| validate_email(v))
                .is_some()
            {
                add("email".into(), "Send Email".into());
            }
            if payload.contains_key("tel") {
                add("call".into(), "Call".into());
            }
            for (field, label) in [
                ("name", "Name"),
                ("org", "Organization"),
                ("birthday", "Birthday"),
            ] {
                if payload.contains_key(field) {
                    add(format!("copy-{field}"), format!("Copy {label}"));
                }
            }
        }
    }
    actions
}

impl Contacts {
    fn load_file(&self, path: &Path) -> Result<Arc<Vec<Contact>>, String> {
        let file = open_regular_file(path).map_err(|e| format!("{e}: {}", path.display()))?;
        let meta = file
            .metadata()
            .map_err(|_| "Cannot inspect contact file".to_owned())?;
        let stamp = file_stamp(&meta);
        if let Some(cached) = self
            .cache
            .lock()
            .unwrap()
            .get(path)
            .filter(|c| c.stamp == stamp)
            .map(|c| Arc::clone(&c.contacts))
        {
            return Ok(cached);
        }
        let mut text = String::new();
        file.take(MAX_FILE_BYTES + 1)
            .read_to_string(&mut text)
            .map_err(|_| "Cannot read vCard file as UTF-8".to_owned())?;
        if text.len() as u64 > MAX_FILE_BYTES {
            return Err("vCard file exceeds 4 MiB limit".into());
        }
        let parsed = Arc::new(parse_vcards(&text));
        let mut cache = self.cache.lock().unwrap();
        if cache.len() >= MAX_CACHE_ENTRIES {
            cache.clear();
        }
        cache.insert(
            path.to_path_buf(),
            CachedVCard {
                stamp,
                contacts: Arc::clone(&parsed),
            },
        );
        Ok(parsed)
    }

    fn load_all(&self, cancelled: &dyn Fn() -> bool) -> Result<Vec<Contact>, String> {
        let mut all = Vec::new();
        for source in &self.sources {
            if self.backend.is_session_locked() {
                self.clear_session();
                return Ok(Vec::new());
            }
            if cancelled() || all.len() >= MAX_CONTACTS {
                break;
            }
            if !is_safe_path(source) {
                if self.explicit_sources {
                    return Err("Contact source path must be absolute".into());
                }
                continue;
            }
            let meta = match source.symlink_metadata() {
                Ok(m) => m,
                Err(_) if !self.explicit_sources => continue,
                Err(_) => {
                    return Err("Cannot access configured contact source".into());
                }
            };
            if meta.file_type().is_symlink() {
                if self.explicit_sources {
                    return Err("Symlinked contact sources are not allowed".into());
                }
                continue;
            }
            if meta.is_dir() {
                // Verify directory without following symlinks on Unix.
                #[cfg(unix)]
                {
                    use rustix::fs::{Mode, OFlags, open};
                    if open(
                        source,
                        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                        Mode::empty(),
                    )
                    .is_err()
                    {
                        if self.explicit_sources {
                            return Err("Cannot open contacts directory".into());
                        }
                        continue;
                    }
                }
                let Ok(entries) = fs::read_dir(source) else {
                    if self.explicit_sources {
                        return Err("Cannot list contacts directory".into());
                    }
                    continue;
                };
                let mut vcf_paths = Vec::new();
                for entry in entries.take(MAX_FILES_PER_DIR).flatten() {
                    if cancelled() {
                        return Ok(Vec::new());
                    }
                    let Ok(name) = entry.file_name().into_string() else {
                        continue;
                    };
                    if is_vcf_filename(&name) {
                        vcf_paths.push(source.join(name));
                    }
                }
                vcf_paths.sort();
                for path in vcf_paths {
                    if self.backend.is_session_locked() {
                        self.clear_session();
                        return Ok(Vec::new());
                    }
                    if cancelled() || all.len() >= MAX_CONTACTS {
                        break;
                    }
                    // Reject symlinks or unreadable files inside directories silently.
                    if let Ok(contacts) = self.load_file(&path) {
                        let remaining = MAX_CONTACTS.saturating_sub(all.len());
                        all.extend(contacts.iter().take(remaining).cloned());
                    }
                }
            } else if meta.is_file() {
                let contacts = self.load_file(source)?;
                let remaining = MAX_CONTACTS.saturating_sub(all.len());
                all.extend(contacts.iter().take(remaining).cloned());
            } else if self.explicit_sources {
                return Err("Contact source is not a regular file or directory".into());
            }
        }
        Ok(all)
    }
}

impl BuiltinPlugin for Contacts {
    fn manifest(&self) -> PluginManifest {
        let mut manifest = builtin_manifest(
            ID,
            "Contacts",
            "Search local vCard contacts, copy details, email or call",
            vec![CommandContribution {
                id: "search".into(),
                title: TITLE.into(),
                subtitle: Some("Search local vCard contacts".into()),
                mode: CommandMode::View,
                keywords: root_command().keywords,
                prefix: None,
                interval_secs: None,
                arguments: vec![],
                preferences: vec![],
            }],
        );
        manifest.preferences = vec![PreferenceSpec {
            name: "sources".into(),
            title: "Contact sources".into(),
            description: "Colon- or comma-separated .vcf files or folders".into(),
            kind: PreferenceKind::Text,
            required: false,
            default_value: Some("~/.local/share/aerocast/contacts".into()),
        }];
        manifest.capabilities.clipboard_write = true;
        manifest.capabilities.filesystem_read = self
            .sources
            .iter()
            .map(|p| p.display().to_string())
            .collect();
        manifest
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        vec![root_command()]
    }

    fn search_on_empty(&self) -> bool {
        true
    }

    fn clear_session(&self) {
        self.cache.lock().unwrap().clear();
    }

    fn search_placeholder(&self, key: &StableCommandKey, action: &str) -> Option<&'static str> {
        (key.as_str() == "builtin.contacts:search" && action == "search").then_some(PLACEHOLDER)
    }

    fn search(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        if self.backend.is_session_locked() {
            self.clear_session();
            return Ok(Vec::new());
        }
        if limit == 0 || cancelled() {
            return Ok(Vec::new());
        }
        if query.len() > MAX_SEARCH_QUERY_BYTES || query.chars().any(char::is_control) {
            return Err("Enter a shorter contact search".into());
        }
        let contacts = self.load_all(cancelled)?;
        if cancelled() || self.backend.is_session_locked() {
            if self.backend.is_session_locked() {
                self.clear_session();
            }
            return Ok(Vec::new());
        }
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        let trimmed_lower = query.trim().to_lowercase();
        let mut matched: Vec<Contact> = contacts
            .into_iter()
            .filter(|c| {
                if words.is_empty() {
                    return true;
                }
                let mut haystack = c.name.to_lowercase();
                if let Some(org) = &c.org {
                    haystack.push(' ');
                    haystack.push_str(&org.to_lowercase());
                }
                if let Some(title) = &c.title {
                    haystack.push(' ');
                    haystack.push_str(&title.to_lowercase());
                }
                for e in &c.emails {
                    haystack.push(' ');
                    haystack.push_str(&e.to_lowercase());
                }
                for p in &c.phones {
                    haystack.push(' ');
                    haystack.push_str(&p.to_lowercase());
                }
                for a in &c.addresses {
                    haystack.push(' ');
                    haystack.push_str(&a.to_lowercase());
                }
                if let Some(note) = &c.note {
                    haystack.push(' ');
                    haystack.push_str(&note.to_lowercase());
                }
                words.iter().all(|w| haystack.contains(w))
            })
            .collect();

        matched.sort_by(|a, b| {
            let a_prefix =
                !trimmed_lower.is_empty() && a.name.to_lowercase().starts_with(&trimmed_lower);
            let b_prefix =
                !trimmed_lower.is_empty() && b.name.to_lowercase().starts_with(&trimmed_lower);
            b_prefix
                .cmp(&a_prefix)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });

        Ok(matched
            .into_iter()
            .take(limit.min(100))
            .map(|c| contact_entry(&c))
            .collect())
    }

    fn execute(
        &self,
        key: &StableCommandKey,
        action: &str,
        payload: &BTreeMap<String, String>,
        _: Option<&str>,
    ) -> PluginActionOutcome {
        if self.backend.is_session_locked() {
            self.clear_session();
            return PluginActionOutcome::Error("Session locked".into());
        }
        if key.as_str() != "builtin.contacts:search" {
            return PluginActionOutcome::Error("Unknown contact command".into());
        }
        if payload.is_empty()
            && let Some(placeholder) = self.search_placeholder(key, action)
        {
            return PluginActionOutcome::PushSearch {
                placeholder: placeholder.into(),
            };
        }
        let (action, suffix) = match action.split_once(':') {
            Some((
                base @ ("copy-email" | "copy-phone" | "copy-address" | "email" | "call"),
                n @ ("1" | "2" | "3" | "4"),
            )) => (base, format!(":{n}")),
            Some(_) => return PluginActionOutcome::Error("Invalid contact action".into()),
            None => (action, String::new()),
        };
        match action {
            "copy-email" | "copy-phone" | "copy-address" | "copy-name" | "copy-org"
            | "copy-birthday" => match payload
                .get(&format!("{}{suffix}", &action[5..]))
                .filter(|s| !s.is_empty())
            {
                Some(value) => PluginActionOutcome::CopyToClipboard {
                    text: value.clone(),
                    concealed: false,
                    hud: Some("Copied contact detail".into()),
                    hide_overlay: true,
                },
                None => PluginActionOutcome::Error("Missing contact detail".into()),
            },
            "email" => match payload
                .get(&format!("email{suffix}"))
                .and_then(|e| validate_email(e))
            {
                Some(email) => PluginActionOutcome::OpenTarget {
                    target: format!("mailto:{email}"),
                    hide_overlay: true,
                },
                None => PluginActionOutcome::Error("Invalid email address".into()),
            },
            "call" => match payload.get(&format!("tel{suffix}")).map_or_else(
                || {
                    payload
                        .get(&format!("phone{suffix}"))
                        .and_then(|p| normalize_tel_for_uri(p))
                },
                |p| validate_tel(p),
            ) {
                Some(tel) => PluginActionOutcome::OpenTarget {
                    target: format!("tel:{tel}"),
                    hide_overlay: true,
                },
                None => PluginActionOutcome::Error("Invalid phone number for call".into()),
            },
            "preview" => {
                let Some(name) = payload.get("name").filter(|s| !s.is_empty()) else {
                    return PluginActionOutcome::Error("Missing contact details".into());
                };
                let markdown = payload
                    .get("card")
                    .cloned()
                    .unwrap_or_else(|| format!("# {name}\n"));
                let mut metadata = Vec::new();
                if let Some(org) = payload.get("org") {
                    metadata.push(("Organization".into(), org.clone()));
                }
                if let Some(title) = payload.get("title") {
                    metadata.push(("Title".into(), title.clone()));
                }
                if let Some(email) = payload.get("email") {
                    metadata.push(("Email".into(), email.clone()));
                }
                if let Some(phone) = payload.get("phone") {
                    metadata.push(("Phone".into(), phone.clone()));
                }
                if let Some(bday) = payload.get("birthday") {
                    metadata.push(("Birthday".into(), bday.clone()));
                }
                PluginActionOutcome::PushDetailWithActions {
                    actions: contact_actions(payload, false),
                    payload: payload.clone(),
                    title: name.clone(),
                    markdown,
                    metadata,
                }
            }
            _ => PluginActionOutcome::Error("Invalid contact action".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cast_platform::MockPlatformBackend;

    fn configured(sources: &str, backend: Arc<MockPlatformBackend>) -> Box<dyn BuiltinPlugin> {
        let mut cfg = AeroCastConfig::default_for_profile(backend.profile());
        cfg.plugin_overrides
            .entry(ID.into())
            .or_default()
            .preferences
            .insert("sources".into(), sources.into());
        plugin(&cfg, backend)
    }

    #[test]
    fn parses_vcard_3_and_4_with_unfolding_and_escapes() {
        let src = concat!(
            "BEGIN:VCARD\r\n",
            "VERSION:3.0\r\n",
            "N:Lovelace;Ada;;Lady;\r\n",
            "FN:Ada Lovelace\r\n",
            "ORG:Analytical Engines\\, Ltd.;Research\r\n",
            "TITLE:Chief Mathematician\r\n",
            "EMAIL;TYPE=INTERNET;TYPE=WORK:ada@engines.example\r\n",
            "TEL;TYPE=CELL:+44 20 7946 0958\r\n",
            "ADR;TYPE=WORK:;;12 St James's Square;London;;SW1Y 4LB;UK\r\n",
            "BDAY:18151210\r\n",
            "NOTE:First programmer\\nWrites notes\\; uses \\\\ escapes and\r\n",
            "  folded continuation\r\n",
            "\tlines.\r\n",
            "END:VCARD\r\n",
            "BEGIN:VCARD\n",
            "VERSION:4.0\n",
            "N:Turing;Alan;;;\n",
            "item1.EMAIL;VALUE=URI:mailto:alan@bletchley.example\n",
            "item2.TEL;VALUE=URI:tel:+44-1908-640404\n",
            "END:VCARD\n",
        );

        let cards = parse_vcards(src);
        assert_eq!(cards.len(), 2);

        let ada = &cards[0];
        assert_eq!(ada.name, "Ada Lovelace");
        assert_eq!(
            ada.org.as_deref(),
            Some("Analytical Engines, Ltd., Research")
        );
        assert_eq!(ada.title.as_deref(), Some("Chief Mathematician"));
        assert_eq!(ada.emails, vec!["ada@engines.example"]);
        assert_eq!(ada.phones, vec!["+44 20 7946 0958"]);
        assert_eq!(
            ada.addresses,
            vec!["12 St James's Square, London, SW1Y 4LB, UK"]
        );
        assert_eq!(ada.birthday.as_deref(), Some("1815-12-10"));
        assert_eq!(
            ada.note.as_deref(),
            Some("First programmer\nWrites notes; uses \\ escapes and folded continuationlines.")
        );

        let alan = &cards[1];
        assert_eq!(alan.name, "Alan Turing");
        assert_eq!(alan.emails, vec!["alan@bletchley.example"]);
        assert_eq!(alan.phones, vec!["+44-1908-640404"]);
    }

    #[test]
    fn search_and_actions_execute_safely() {
        let tmp = tempfile::tempdir().unwrap();
        let vcf = tmp.path().join("team.vcf");
        fs::write(
            &vcf,
            concat!(
                "BEGIN:VCARD\n",
                "VERSION:4.0\n",
                "FN:Grace Hopper\n",
                "ORG:US Navy\n",
                "EMAIL;TYPE=WORK:grace@navy.example\n",
                "TEL;TYPE=WORK:+1 (555) 234-5678\n",
                "ADR;TYPE=HOME:;;100 Compiler Way;Arlington;VA;22201;USA\n",
                "END:VCARD\n",
            ),
        )
        .unwrap();

        let backend = Arc::new(MockPlatformBackend::default());
        let p = configured(&tmp.path().display().to_string(), backend);
        assert!(p.search_on_empty());

        let root = p.root_items();
        assert_eq!(root.len(), 1);
        assert_eq!(root[0].stable_key.as_str(), "builtin.contacts:search");
        assert!(matches!(
            p.execute(&root[0].stable_key, "search", &BTreeMap::new(), None),
            PluginActionOutcome::PushSearch { placeholder } if placeholder == PLACEHOLDER
        ));

        let rows = p.search("navy grace", 10, &|| false).unwrap();
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row.title, "Grace Hopper");

        assert!(matches!(
            p.execute(&row.stable_key, "copy-email", &row.payload, None),
            PluginActionOutcome::CopyToClipboard { text, .. } if text == "grace@navy.example"
        ));
        assert!(matches!(
            p.execute(&row.stable_key, "copy-phone", &row.payload, None),
            PluginActionOutcome::CopyToClipboard { text, .. } if text == "+1 (555) 234-5678"
        ));
        assert!(matches!(
            p.execute(&row.stable_key, "copy-address", &row.payload, None),
            PluginActionOutcome::CopyToClipboard { text, .. } if text.contains("100 Compiler Way")
        ));
        assert!(matches!(
            p.execute(&row.stable_key, "email", &row.payload, None),
            PluginActionOutcome::OpenTarget { target, .. } if target == "mailto:grace@navy.example"
        ));
        assert!(matches!(
            p.execute(&row.stable_key, "call", &row.payload, None),
            PluginActionOutcome::OpenTarget { target, .. } if target == "tel:+1 555 234-5678"
        ));
        assert!(matches!(
            p.execute(&row.stable_key, "preview", &row.payload, None),
            PluginActionOutcome::PushDetailWithActions { title, markdown, actions, .. }
                if title == "Grace Hopper" && markdown.contains("grace@navy.example")
                    && actions.iter().any(|a| a.id.0 == "copy")
        ));

        // Reject injected mailto / tel payloads
        let mut evil = row.payload.clone();
        evil.insert("email:1".into(), "other@example.org".into());
        assert!(matches!(
            p.execute(&row.stable_key, "copy-email:1", &evil, None),
            PluginActionOutcome::CopyToClipboard { text, .. } if text == "other@example.org"
        ));
        evil.insert("email:1".into(), "other%0a@example.org".into());
        assert!(matches!(
            p.execute(&row.stable_key, "email:1", &evil, None),
            PluginActionOutcome::Error(_)
        ));
        evil.insert(
            "email".into(),
            "grace@navy.example\r\nBcc:evil@x.test".into(),
        );
        evil.insert("tel".into(), "+1555;evil".into());
        assert!(matches!(
            p.execute(&row.stable_key, "email", &evil, None),
            PluginActionOutcome::Error(_)
        ));
        assert!(matches!(
            p.execute(&row.stable_key, "call", &evil, None),
            PluginActionOutcome::Error(_)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinked_vcards() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tmp.path().join("outside.vcf");
        fs::write(
            &outside,
            "BEGIN:VCARD\nFN:Secret Contact\nEMAIL:secret@example.org\nEND:VCARD\n",
        )
        .unwrap();

        // 1. Symlink inside a scanned directory is skipped.
        let dir = tmp.path().join("contacts");
        fs::create_dir(&dir).unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("link.vcf")).unwrap();
        let backend = Arc::new(MockPlatformBackend::default());
        let p_dir = configured(&dir.display().to_string(), backend.clone());
        assert!(p_dir.search("", 10, &|| false).unwrap().is_empty());

        // 2. Explicit symlink source fails closed with an error.
        let link = tmp.path().join("direct.vcf");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        let p_direct = configured(&link.display().to_string(), backend);
        assert!(p_direct.search("", 10, &|| false).is_err());
    }

    #[test]
    fn fails_closed_when_session_locked() {
        let tmp = tempfile::tempdir().unwrap();
        let vcf = tmp.path().join("private.vcf");
        fs::write(
            &vcf,
            "BEGIN:VCARD\nFN:Private Person\nEMAIL:private@example.org\nEND:VCARD\n",
        )
        .unwrap();
        let backend = Arc::new(MockPlatformBackend::default());
        let p = configured(&vcf.display().to_string(), backend.clone());

        let rows = p.search("private", 10, &|| false).unwrap();
        assert_eq!(rows.len(), 1);

        *backend.locked.lock().unwrap() = true;
        assert!(p.search("private", 10, &|| false).unwrap().is_empty());
        assert!(matches!(
            p.execute(&rows[0].stable_key, "copy-email", &rows[0].payload, None),
            PluginActionOutcome::Error(msg) if msg == "Session locked"
        ));
    }
}
