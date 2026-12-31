//! Opt-in, static Raycast imports. No package code runs, even on activation.
use super::*;
use std::io::Read;
use std::path::Path;
use std::sync::OnceLock;

const ID: &str = "builtin.raycast";

pub(super) fn plugin(
    config: &AeroCastConfig,
    _backend: Arc<dyn PlatformBackend>,
) -> Box<dyn BuiltinPlugin> {
    let packages = config
        .plugin_overrides
        .get(ID)
        .into_iter()
        .flat_map(|o| &o.preferences)
        .filter_map(|(key, path)| {
            let name = key.strip_prefix("package.")?;
            let dir = expand_tilde(path);
            (identifier(name)
                && dir.is_absolute()
                && config.is_plugin_enabled(&format!("ext.{name}")))
            .then(|| (name.to_owned(), dir))
        })
        .take(16)
        .collect();
    Box::new(Raycast {
        packages,
        schemes: config.security.allowed_url_schemes.clone(),
        catalog: OnceLock::new(),
    })
}

struct Raycast {
    packages: Vec<(String, PathBuf)>,
    schemes: Vec<String>,
    catalog: OnceLock<BTreeMap<StableCommandKey, Import>>,
}

struct Import {
    entry: CatalogEntry,
    outcome: PluginActionOutcome,
}

impl BuiltinPlugin for Raycast {
    fn manifest(&self) -> PluginManifest {
        builtin_manifest(
            ID,
            "Raycast",
            "Import static commands from local Raycast extensions",
            vec![CommandContribution {
                id: "index".into(),
                title: "Raycast Extensions".into(),
                subtitle: None,
                mode: CommandMode::RootItemProvider,
                keywords: vec!["raycast".into()],
                prefix: None,
                interval_secs: None,
                arguments: vec![],
                preferences: vec![],
            }],
        )
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        self.catalog
            .get_or_init(|| {
                let mut catalog = BTreeMap::new();
                for (name, dir) in &self.packages {
                    match import_package(name, dir, &self.schemes) {
                        Some(items) => catalog.extend(items),
                        None => tracing::warn!(
                            "Cannot import Raycast package {name}: invalid or inaccessible package"
                        ),
                    }
                }
                catalog
            })
            .values()
            .map(|i| i.entry.clone())
            .collect()
    }

    fn execute(
        &self,
        key: &StableCommandKey,
        action: &str,
        _: &BTreeMap<String, String>,
        _: Option<&str>,
    ) -> PluginActionOutcome {
        // Bind activation to the indexed snapshot; never take a target from the caller.
        let Some(item) = self.catalog.get().and_then(|catalog| catalog.get(key)) else {
            return PluginActionOutcome::Error("Unknown Raycast command".into());
        };
        match (action, &item.outcome) {
            ("copy-text", PluginActionOutcome::CopyToClipboard { .. }) => item.outcome.clone(),
            ("copy-key", _) => settings::copy_text(key.as_str(), "Copied command key"),
            ("copy-url", PluginActionOutcome::OpenTarget { target, .. }) => {
                settings::copy_text(target, "Copied URL")
            }
            ("copy-markdown", PluginActionOutcome::PushDetail { markdown, .. })
                if item.entry.actions[0].id.0 == "detail" =>
            {
                settings::copy_text(markdown, "Copied Markdown")
            }
            ("preview", PluginActionOutcome::OpenTarget { target: text, .. })
            | ("preview", PluginActionOutcome::CopyToClipboard { text, .. }) => {
                PluginActionOutcome::PushDetailWithActions {
                    title: item.entry.title.clone(),
                    markdown: text
                        .lines()
                        .map(|line| format!("    {line}"))
                        .collect::<Vec<_>>()
                        .join("\n"),
                    metadata: vec![("Command".into(), key.as_str().into())],
                    // "copy" on a detail frame copies rendered Markdown, not the source literal.
                    actions: if item.entry.actions[0].id.0 == "copy" {
                        vec![settings::action("copy-text", "Copy Text")]
                    } else {
                        vec![
                            item.entry.actions[0].clone(),
                            settings::action("copy-url", "Copy URL"),
                        ]
                    },
                    payload: BTreeMap::new(),
                }
            }
            _ if item.entry.actions[0].id.0 == action => item.outcome.clone(),
            _ => PluginActionOutcome::Error("Unknown Raycast command or action".into()),
        }
    }
}

fn is_bidi_or_invisible(c: char) -> bool {
    matches!(
        c as u32,
        0x061c | 0x200b..=0x200f | 0x2028..=0x202e | 0x2066..=0x2069 | 0xfeff
    )
}

fn has_unsafe_inline_chars(s: &str) -> bool {
    s.chars().any(|c| c.is_control() || is_bidi_or_invisible(c))
}

fn has_unsafe_text_chars(s: &str) -> bool {
    s.chars()
        .any(|c| (c.is_control() && !matches!(c, '\n' | '\t')) || is_bidi_or_invisible(c))
}

fn is_windows_reserved_name(s: &str) -> bool {
    let upper = s.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

fn identifier(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 80
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        && !is_windows_reserved_name(s)
}

fn import_package(
    name: &str,
    dir: &Path,
    schemes: &[String],
) -> Option<BTreeMap<StableCommandKey, Import>> {
    let package = Directory::open(dir)?;
    let json = package.read("package.json", 128 * 1024)?;
    let manifest = PluginManifest::from_raycast_package_json(&json).ok()?;
    manifest.validate_external().ok()?;
    if manifest.id.as_str() != format!("ext.{name}") || manifest.commands.len() > 32 {
        return None;
    }
    // The common importer normalizes unknown modes and drops arguments. Check the
    // original declarations too, so those commands cannot silently become runnable.
    let raw: serde_json::Value = serde_json::from_str(&json).ok()?;
    // Mirror the common importer's exclusion before pairing by position.
    let mut commands = raw
        .get("commands")?
        .as_array()?
        .iter()
        .filter(|decl| decl.get("mode").and_then(|v| v.as_str()) != Some("menu-bar"));
    let src = package.child("src");
    let mut items = BTreeMap::new();
    for cmd in manifest.commands {
        let declaration = commands.next()?;
        if declaration.get("name")?.as_str()? != cmd.id
            || !identifier(&cmd.id)
            || cmd.title.trim().is_empty()
            || cmd.title.len() > 160
            || has_unsafe_inline_chars(&cmd.title)
            || cmd.keywords.len() > 32
            || cmd
                .keywords
                .iter()
                .any(|kw| kw.chars().count() > 64 || has_unsafe_inline_chars(kw))
        {
            return None;
        }
        let key = StableCommandKey::new(ID, &format!("{name}/{}", cmd.id));
        let supported = || {
            if !manifest.preferences.is_empty()
                || declaration.get("interval").is_some()
                || ["arguments", "preferences"].iter().any(|k| {
                    declaration
                        .get(*k)
                        .is_some_and(|v| !v.as_array().is_some_and(Vec::is_empty))
                })
            {
                return None;
            }
            let mode = declaration.get("mode")?.as_str()?;
            let ext = match mode {
                "view" => "tsx",
                "no-view" => "ts",
                _ => return None,
            };
            let source = src
                .as_ref()?
                .read(&format!("{}.{ext}", cmd.id), 16 * 1024)?;
            literal_action(mode, &source, &cmd.title, schemes)
        };
        let (action, label, outcome) = supported().unwrap_or_else(|| (
            "why", "Show Compatibility Limits".into(),
            PluginActionOutcome::PushDetail {
                title: "Unsupported Raycast command".into(),
                markdown: "Only static Detail, HTTPS open and text Clipboard.copy commands are supported. Check the source file, URL policy and manifest. Arguments, preferences, intervals and dynamic code require a sandboxed runtime. See docs/raycast.md.".into(),
                metadata: vec![("Command".into(), format!("{name}/{}", cmd.id))],
            }
        ));
        let mut keywords = cmd.keywords;
        keywords.extend(["raycast".into(), name.into(), cmd.id]);
        let mut entry = CatalogEntry {
            stable_key: key.clone(),
            plugin_id: PluginId::new(ID),
            title: cmd.title,
            subtitle: Some(format!("Raycast · {name} · {label}")),
            keywords,
            icon: IconSpec::Symbol("zap".into()),
            category: "Raycast".into(),
            priority: 0,
            actions: vec![ActionNode {
                id: ActionId(action.into()),
                title: label,
                shortcut: Some("Enter".into()),
                destructive: false,
                section: None,
            }],
            payload: BTreeMap::new(),
        };
        match action {
            "open" => {
                entry
                    .actions
                    .push(settings::action("preview", "Preview URL"));
                entry.actions.push(settings::action("copy-url", "Copy URL"));
            }
            "copy" => entry
                .actions
                .push(settings::action("preview", "Preview Text")),
            "detail" => entry
                .actions
                .push(settings::action("copy-markdown", "Copy Markdown")),
            _ => {}
        }
        entry
            .actions
            .push(settings::action("copy-key", "Copy Command Key"));
        if items.insert(key, Import { entry, outcome }).is_some() {
            return None;
        }
    }
    Some(items)
}

// Recognize a complete, closed grammar, never matching fragments inside arbitrary JS.
struct Source<'a>(&'a str);

impl Source<'_> {
    fn token(&mut self, token: &str) -> Option<()> {
        let rest = self.0.trim_start().strip_prefix(token)?;
        if token.ends_with(char::is_alphanumeric)
            && rest.starts_with(|c: char| c.is_alphanumeric() || c == '_' || c == '$')
        {
            return None;
        }
        self.0 = rest;
        Some(())
    }

    fn string(&mut self) -> Option<String> {
        let input = self.0.trim_start();
        if let Some(body) = input.strip_prefix('\'') {
            let (value, rest) = body.split_once('\'')?;
            if value.contains(['\\', '\r', '\n']) {
                return None;
            }
            self.0 = rest;
            return Some(value.into());
        }
        let mut stream = serde_json::Deserializer::from_str(input).into_iter::<String>();
        let value = stream.next()?.ok()?;
        self.0 = &input[stream.byte_offset()..];
        Some(value)
    }
}

fn literal_action(
    mode: &str,
    source: &str,
    title: &str,
    schemes: &[String],
) -> Option<(&'static str, String, PluginActionOutcome)> {
    let mut s = Source(source);
    s.token("import")?;
    s.token("{")?;
    let api = match mode {
        "view" => "Detail",
        "no-view" if s.0.trim_start().starts_with("open") => "open",
        "no-view" => "Clipboard",
        _ => return None,
    };
    s.token(api)?;
    let _ = s.token(",");
    s.token("}")?;
    s.token("from")?;
    if s.string()? != "@raycast/api" {
        return None;
    }
    let _ = s.token(";");
    s.token("export")?;
    s.token("default")?;
    if mode == "no-view" {
        s.token("async")?;
    }
    s.token("function")?;
    let _ = s.token("Command").or_else(|| s.token("main"));
    s.token("(")?;
    s.token(")")?;
    s.token("{")?;
    let result = if api == "Detail" {
        s.token("return")?;
        // A newline directly after `return` changes the meaning in JS.
        if s.0[..s.0.len() - s.0.trim_start().len()].contains(['\r', '\n', '\u{2028}', '\u{2029}'])
        {
            return None;
        }
        let parens = s.token("(").is_some();
        s.token("<Detail")?;
        s.token("markdown")?;
        s.token("=")?;
        let braces = s.token("{").is_some();
        let markdown = s.string()?;
        if has_unsafe_text_chars(&markdown) {
            return None;
        }
        if braces {
            s.token("}")?;
        }
        s.token("/>")?;
        if parens {
            s.token(")")?;
        }
        (
            "detail",
            "Show Detail".into(),
            PluginActionOutcome::PushDetail {
                title: title.into(),
                markdown,
                metadata: vec![],
            },
        )
    } else {
        s.token("await")?;
        s.token(api)?;
        if api == "Clipboard" {
            s.token(".copy")?;
        }
        s.token("(")?;
        let text = s.string()?;
        s.token(")")?;
        if api == "open" {
            if !text.starts_with("https://")
                || text.contains(['\\', '{', '}'])
                || text
                    .chars()
                    .any(|c| c.is_control() || c.is_whitespace() || is_bidi_or_invisible(c))
            {
                return None;
            }
            let target = sanitize_quicklink_url(&text, "", schemes).ok()?;
            let url = url::Url::parse(&target).ok()?;
            if !url.username().is_empty() || url.password().is_some() {
                return None;
            }
            (
                "open",
                format!("Open {}", url.host_str()?),
                PluginActionOutcome::OpenTarget {
                    target,
                    hide_overlay: true,
                },
            )
        } else {
            if has_unsafe_text_chars(&text) {
                return None;
            }
            (
                "copy",
                "Copy Text".into(),
                PluginActionOutcome::CopyToClipboard {
                    text,
                    concealed: false,
                    hud: Some("Copied Raycast text".into()),
                    hide_overlay: true,
                },
            )
        }
    };
    let _ = s.token(";");
    s.token("}")?;
    let _ = s.token(";");
    s.0.trim().is_empty().then_some(result)
}

// Only read fixed package-relative components. Pin directories on Unix and
// refuse symlinks, devices, and blocking FIFOs during indexing.
#[cfg(unix)]
struct Directory(std::os::fd::OwnedFd);

#[cfg(unix)]
impl Directory {
    fn open(path: &Path) -> Option<Self> {
        use rustix::fs::{CWD, Mode, OFlags, openat};
        openat(
            CWD,
            path,
            OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .ok()
        .map(Self)
    }

    fn child(&self, name: &str) -> Option<Self> {
        use rustix::fs::{Mode, OFlags, openat};
        openat(
            &self.0,
            name,
            OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .ok()
        .map(Self)
    }

    fn file(&self, name: &str) -> Option<std::fs::File> {
        use rustix::fs::{Mode, OFlags, openat};
        openat(
            &self.0,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .ok()
        .map(Into::into)
    }
}

#[cfg(not(unix))]
struct Directory(PathBuf);

#[cfg(not(unix))]
impl Directory {
    fn open(path: &Path) -> Option<Self> {
        path.symlink_metadata()
            .ok()?
            .is_dir()
            .then(|| Self(path.into()))
    }
    fn child(&self, name: &str) -> Option<Self> {
        Self::open(&self.0.join(name))
    }
    fn file(&self, name: &str) -> Option<std::fs::File> {
        let path = self.0.join(name);
        if !path.symlink_metadata().ok()?.is_file() {
            return None;
        }
        std::fs::File::open(path).ok()
    }
}

impl Directory {
    fn read(&self, name: &str, limit: u64) -> Option<String> {
        let file = self.file(name)?;
        let stat = file.metadata().ok()?;
        if !stat.is_file() || stat.len() > limit {
            return None;
        }
        let mut source = String::new();
        file.take(limit + 1).read_to_string(&mut source).ok()?;
        (source.len() as u64 <= limit).then_some(source)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cast_platform::{MockPlatformBackend, OsProfile};
    use std::fs;

    const OPEN: &str = r#"import { open } from "@raycast/api";
        export default async function Command() {
            await open("https://example.org/docs");
        }"#;

    fn fixture() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("src")).unwrap();
        fs::write(
            dir.path().join("package.json"),
            r#"{
            "name": "guide",
            "scripts": {"install":"unsupported"},
            "commands": [
                {"name":"hidden","title":"Menu","mode":"menu-bar"},
                {"name":"docs","title":"Documentation","mode":"no-view","keywords":["help"]},
                {"name":"note","title":"Show Note","mode":"view"},
                {"name":"copy","title":"Copy Greeting","mode":"no-view"},
                {"name":"dynamic","title":"Dynamic","mode":"no-view","arguments":[{"name":"q"}]}
            ]
        }"#,
        )
        .unwrap();
        fs::write(dir.path().join("src/docs.ts"), OPEN).unwrap();
        fs::write(dir.path().join("src/dynamic.ts"), OPEN).unwrap();
        fs::write(dir.path().join("src/note.tsx"), r##"import { Detail } from "@raycast/api";
            export default function Command() { return (<Detail markdown={"# Hello\nWorld"} />); }"##).unwrap();
        fs::write(
            dir.path().join("src/copy.ts"),
            "import { Clipboard } from '@raycast/api';
            export default async function main() { await Clipboard.copy('Hello!'); }",
        )
        .unwrap();
        dir
    }

    #[test]
    fn opt_in_snapshot_and_activation() {
        let dir = fixture();
        let mut config = AeroCastConfig::parse_for_profile(
            &format!(
                "[plugins.\"builtin.raycast\".preferences]\n\"package.guide\" = '{}'",
                dir.path().display()
            ),
            OsProfile::Macos,
        )
        .unwrap();
        let backend = Arc::new(MockPlatformBackend::default());
        let provider = plugin(&config, backend.clone());
        let entries = provider.root_items();
        assert_eq!(entries.len(), 4);
        assert!(entries.iter().all(|e| e.payload.is_empty()));
        assert!(
            entries
                .iter()
                .any(|e| e.keywords.iter().any(|k| k == "help"))
        );
        fs::remove_file(dir.path().join("src/docs.ts")).unwrap();
        let execute = |cmd: &str, action: &str| {
            provider.execute(
                &StableCommandKey::new(ID, &format!("guide/{cmd}")),
                action,
                &BTreeMap::from([("target".into(), "file:///tmp/forged".into())]),
                None,
            )
        };
        assert!(
            matches!(execute("docs", "open"), PluginActionOutcome::OpenTarget {target, ..} if target == "https://example.org/docs")
        );
        assert!(matches!(execute("docs", "copy-url"),
            PluginActionOutcome::CopyToClipboard { text, .. } if text == "https://example.org/docs"));
        assert!(matches!(execute("copy", "preview"),
            PluginActionOutcome::PushDetailWithActions { markdown, actions, .. }
                if markdown.trim() == "Hello!" && actions[0].id.0 == "copy-text"));
        assert!(matches!(
            execute("dynamic", "copy-markdown"),
            PluginActionOutcome::Error(_)
        ));
        assert!(
            matches!(execute("copy", "copy"), PluginActionOutcome::CopyToClipboard {text, ..} if text == "Hello!")
        );
        assert!(
            matches!(execute("note", "detail"), PluginActionOutcome::PushDetail {markdown, ..} if markdown == "# Hello\nWorld")
        );
        assert!(matches!(
            execute("dynamic", "why"),
            PluginActionOutcome::PushDetail { .. }
        ));
        for cmd in ["note", "dynamic", "missing"] {
            assert!(matches!(
                execute(cmd, "open"),
                PluginActionOutcome::Error(_)
            ));
        }
        config
            .plugin_overrides
            .entry("ext.guide".into())
            .or_default()
            .enabled = false;
        assert!(plugin(&config, backend).root_items().is_empty());
    }

    #[test]
    fn reject_extra_code_dynamic_inputs_and_disallowed_urls() {
        let schemes = vec!["https".into(), "file".into(), "http".into()];
        for source in [
            format!("// {OPEN}"),
            format!("{OPEN}\nrun()"),
            OPEN.replace("await", "run(); await"),
            OPEN.replace("\"https://example.org/docs\"", "process.env.URL"),
            OPEN.replace("https:", "http:"),
            OPEN.replace("https:", "file:"),
            OPEN.replace("example.org", "example.org@elsewhere.org"),
        ] {
            assert!(literal_action("no-view", &source, "", &schemes).is_none());
        }
        assert!(literal_action("no-view", OPEN, "", &[]).is_none());
    }

    #[test]
    fn reject_mismatched_packages_and_unsafe_command_names() {
        let dir = fixture();
        assert!(import_package("other", dir.path(), &[]).is_none());
        let path = dir.path().join("package.json");
        let json = fs::read_to_string(&path).unwrap();
        for name in ["../outside", "copy", "a:b"] {
            fs::write(&path, json.replace("docs", name)).unwrap();
            assert!(import_package("guide", dir.path(), &[]).is_none());
        }
    }

    #[cfg(unix)]
    #[test]
    fn source_symlink_is_not_followed() {
        let dir = fixture();
        let path = dir.path().join("src/docs.ts");
        fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink("dynamic.ts", path).unwrap();
        let items = import_package("guide", dir.path(), &["https".into()]).unwrap();
        assert_eq!(
            items[&StableCommandKey::new(ID, "guide/docs")]
                .entry
                .actions[0]
                .id
                .0,
            "why"
        );
    }

    #[test]
    fn rejects_nul_control_bidi_and_oversized_keywords() {
        let schemes = vec!["https".into()];
        for bad in [
            r#"import { Clipboard } from "@raycast/api"; export default async function Command() { await Clipboard.copy("hi\u0000there"); }"#,
            r#"import { Clipboard } from "@raycast/api"; export default async function Command() { await Clipboard.copy("hi\u001b[31m"); }"#,
            r#"import { Clipboard } from "@raycast/api"; export default async function Command() { await Clipboard.copy("hi\u202ethere"); }"#,
            r#"import { Clipboard } from "@raycast/api"; export default async function Command() { await Clipboard.copy("hi\u061cthere"); }"#,
            r#"import { Clipboard } from "@raycast/api"; export default async function Command() { await Clipboard.copy("hi\u200fthere"); }"#,
            r#"import { Clipboard } from "@raycast/api"; export default async function Command() { await Clipboard.copy("hi\ufeffthere"); }"#,
        ] {
            assert!(literal_action("no-view", bad, "Copy", &schemes).is_none());
        }
        for bad in [
            r#"import { Detail } from "@raycast/api"; export default function Command() { return (<Detail markdown={"hi\u0000there"} />); }"#,
            r#"import { Detail } from "@raycast/api"; export default function Command() { return (<Detail markdown={"hi\u2066there"} />); }"#,
            r#"import { Detail } from "@raycast/api"; export default function Command() { return (<Detail markdown={"hi\u200bthere"} />); }"#,
        ] {
            assert!(literal_action("view", bad, "Detail", &schemes).is_none());
        }

        let dir = fixture();
        let pkg = dir.path().join("package.json");
        let base = fs::read_to_string(&pkg).unwrap();
        // Bidi char in title
        fs::write(&pkg, base.replace("Documentation", "Doc\u{202e}s")).unwrap();
        assert!(import_package("guide", dir.path(), &schemes).is_none());
        // Bidi char in keywords
        fs::write(&pkg, base.replace("\"help\"", "\"he\u{200f}lp\"")).unwrap();
        assert!(import_package("guide", dir.path(), &schemes).is_none());
        // Oversized keyword (> 64 chars)
        let long_kw = "k".repeat(65);
        fs::write(&pkg, base.replace("\"help\"", &format!("\"{long_kw}\""))).unwrap();
        assert!(import_package("guide", dir.path(), &schemes).is_none());
        // Too many keywords (> 32)
        let many_kw = (0..33)
            .map(|i| format!("\"k{i}\""))
            .collect::<Vec<_>>()
            .join(",");
        fs::write(&pkg, base.replace("\"help\"", &many_kw)).unwrap();
        assert!(import_package("guide", dir.path(), &schemes).is_none());
    }

    #[test]
    fn rejects_windows_reserved_device_names() {
        for reserved in [
            "con", "CON", "Prn", "AUX", "nul", "NUL", "com1", "COM9", "lpt1", "LPT9",
        ] {
            assert!(!identifier(reserved), "expected {reserved} to be rejected");
        }
        for allowed in ["console", "con1", "com0", "lpt0", "guide"] {
            assert!(identifier(allowed), "expected {allowed} to be allowed");
        }
    }
}
