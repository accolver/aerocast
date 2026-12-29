//! Pure global auto-expanding snippets engine.
//!
//! Tracks a bounded zeroized rolling buffer (max 64 characters), enforces password-manager
//! and session-lock fail-closed exclusions, checks clean keyword boundaries, and expands
//! matched templates via `cast_plugins_builtin::snippets::expand_template_rich`.

use cast_config::AeroCastConfig;
use cast_platform::{FrontmostApp, OsProfile};
use cast_plugins_builtin::snippets::{Expansion, expand_template_rich};
use jiff::civil::DateTime;
use std::cmp::Reverse;
use std::collections::BTreeMap;
use zeroize::{Zeroize, Zeroizing};

/// Hard cap on the rolling keystroke buffer length (in Unicode scalar values).
pub const MAX_BUFFER_CHARS: usize = 64;

/// A matched auto-expansion keyword ready to replace in the focused application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchedSnippet {
    pub keyword: String,
    pub backspace_count: usize,
    pub template: String,
}

/// Stateful, zeroizing auto-expansion matcher for global snippet keywords.
#[derive(Debug)]
pub struct AutoExpander {
    entries: Vec<(String, String)>,
    excluded_apps: Vec<String>,
    buffer: Zeroizing<String>,
    enabled: bool,
}

impl AutoExpander {
    pub fn launcher_match(
        &self,
        query: &str,
        origin: Option<&FrontmostApp>,
        config: &cast_config::SnippetsConfig,
    ) -> Option<String> {
        if !self.enabled || self.is_app_excluded(origin?) {
            return None;
        }
        let input = match config.expand_trigger.as_str() {
            "delimiter" => query.strip_suffix(' ')?,
            "immediate" => query,
            _ => return None,
        };
        // Entries are ordered longest first. A query prefix is search context,
        // not template text: never forward it to the destination application.
        self.entries.iter().find_map(|(keyword, body)| {
            let prefix = input.strip_suffix(keyword.as_str())?;
            let matches = match config.word_boundary.as_str() {
                "exact" => prefix.is_empty(),
                "word" => is_clean_boundary(prefix.chars().next_back()),
                "anywhere" => true,
                _ => false,
            };
            matches.then(|| body.clone())
        })
    }

    /// Creates a disabled expander with no entries.
    pub fn disabled() -> Self {
        Self {
            entries: Vec::new(),
            excluded_apps: Vec::new(),
            buffer: Zeroizing::new(String::new()),
            enabled: false,
        }
    }

    /// Creates a configured expander with sorted `(keyword, template)` entries.
    pub fn new(entries: Vec<(String, String)>, excluded_apps: Vec<String>, enabled: bool) -> Self {
        let mut expander = Self {
            entries: Vec::new(),
            excluded_apps: normalize_exclusions(excluded_apps),
            buffer: Zeroizing::new(String::new()),
            enabled,
        };
        expander.set_entries(entries);
        expander
    }

    /// Builds an `AutoExpander` directly from `AeroCastConfig`, `OsProfile`, and loaded snippet entries.
    pub fn from_config(
        config: &AeroCastConfig,
        profile: OsProfile,
        entries: Vec<(String, String)>,
    ) -> Self {
        let excluded_apps = config.snippets.effective_expand_excluded_apps(profile);
        Self::new(entries, excluded_apps, config.snippets.auto_expand)
    }

    /// Reloads entries, exclusions, and enabled flag while wiping the rolling buffer.
    pub fn reload(
        &mut self,
        config: &AeroCastConfig,
        profile: OsProfile,
        entries: Vec<(String, String)>,
    ) {
        self.clear();
        self.excluded_apps =
            normalize_exclusions(config.snippets.effective_expand_excluded_apps(profile));
        self.enabled = config.snippets.auto_expand;
        self.set_entries(entries);
    }

    /// Returns whether global auto-expansion is currently enabled.
    #[allow(dead_code)]
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Returns the number of registered auto-expand snippet keywords.
    #[allow(dead_code)]
    pub fn entries_len(&self) -> usize {
        self.entries.len()
    }

    /// Zeroizes and empties the rolling character buffer.
    /// Must be called immediately on session lock, sleep, or active-application switches.
    pub fn clear(&mut self) {
        self.buffer.zeroize();
    }

    /// Clears the rolling buffer on foreground application switches.
    #[allow(dead_code)]
    pub fn on_app_switch(&mut self) {
        self.clear();
    }

    /// Processes a single typed character in `frontmost` while `locked` indicates session lock state.
    ///
    /// Fails closed (clears buffer and returns `None`) when disabled, locked, frontmost app is
    /// unknown, or frontmost app matches any excluded password manager / denylisted app.
    #[allow(dead_code)]
    pub fn on_char(
        &mut self,
        ch: char,
        frontmost: Option<&FrontmostApp>,
        locked: bool,
    ) -> Option<MatchedSnippet> {
        if !self.enabled || locked {
            self.clear();
            return None;
        }
        let Some(app) = frontmost else {
            self.clear();
            return None;
        };
        if self.is_app_excluded(app) {
            self.clear();
            return None;
        }

        match ch {
            '\n' | '\r' | '\t' | '\x1b' => {
                self.clear();
                return None;
            }
            '\x08' | '\x7f' => {
                self.buffer.pop();
                return None;
            }
            c if c.is_control() => {
                self.clear();
                return None;
            }
            _ => {}
        }

        self.push_bounded(ch);

        for (keyword, template) in &self.entries {
            if let Some(prefix) = self.buffer.strip_suffix(keyword.as_str())
                && is_clean_boundary(prefix.chars().next_back())
            {
                let matched = MatchedSnippet {
                    keyword: keyword.clone(),
                    backspace_count: keyword.chars().count(),
                    template: template.clone(),
                };
                self.clear();
                return Some(matched);
            }
        }

        None
    }

    /// Expands a matched snippet using the current local wall clock time.
    #[allow(dead_code)]
    pub fn expand_matched(
        &self,
        matched: &MatchedSnippet,
        clipboard: Option<&str>,
        selection: Option<&str>,
    ) -> Result<Expansion, &'static str> {
        self.expand_matched_at(matched, clipboard, selection, jiff::Zoned::now().datetime())
    }

    /// Deterministic expansion variant taking an explicit `DateTime`.
    #[allow(dead_code)]
    pub fn expand_matched_at(
        &self,
        matched: &MatchedSnippet,
        clipboard: Option<&str>,
        selection: Option<&str>,
        now: DateTime,
    ) -> Result<Expansion, &'static str> {
        expand_template_rich(
            &matched.template,
            clipboard,
            selection,
            &BTreeMap::new(),
            now,
        )
    }

    fn set_entries(&mut self, entries: Vec<(String, String)>) {
        let mut filtered: Vec<(String, String)> = entries
            .into_iter()
            .filter(|(kw, tpl)| {
                let len = kw.chars().count();
                len >= 2 && len <= MAX_BUFFER_CHARS && !tpl.is_empty()
            })
            .collect();
        // Sort longest keywords first, then lexicographically for deterministic matching.
        filtered.sort_by(|a, b| {
            Reverse(a.0.chars().count())
                .cmp(&Reverse(b.0.chars().count()))
                .then_with(|| a.0.cmp(&b.0))
        });
        self.entries = filtered;
    }

    fn push_bounded(&mut self, ch: char) {
        self.buffer.push(ch);
        let count = self.buffer.chars().count();
        if count > MAX_BUFFER_CHARS {
            let excess = count - MAX_BUFFER_CHARS;
            if let Some((byte_idx, _)) = self.buffer.char_indices().nth(excess) {
                self.buffer.drain(..byte_idx);
            }
        }
    }

    fn is_app_excluded(&self, frontmost: &FrontmostApp) -> bool {
        let app_id = frontmost.app_id.trim();
        let name = frontmost.name.trim();
        if app_id.is_empty() && name.is_empty() {
            return true;
        }
        self.excluded_apps.iter().any(|excl| {
            (!app_id.is_empty() && app_id.eq_ignore_ascii_case(excl))
                || (!name.is_empty() && name.eq_ignore_ascii_case(excl))
        })
    }
}

fn normalize_exclusions(apps: Vec<String>) -> Vec<String> {
    let mut out = Vec::with_capacity(apps.len());
    for app in apps {
        let norm = app.trim().to_ascii_lowercase();
        if !norm.is_empty() && !out.contains(&norm) {
            out.push(norm);
        }
    }
    out
}

fn is_clean_boundary(prev: Option<char>) -> bool {
    match prev {
        None => true,
        Some(c) => c.is_whitespace() || (!c.is_alphanumeric() && c != '_'),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor_app() -> FrontmostApp {
        FrontmostApp {
            pid: 4242,
            process_start_time: 100,
            app_id: "org.example.Editor".into(),
            name: "Editor".into(),
        }
    }

    fn type_str(
        expander: &mut AutoExpander,
        input: &str,
        app: Option<&FrontmostApp>,
        locked: bool,
    ) -> Option<MatchedSnippet> {
        let mut last = None;
        for ch in input.chars() {
            if let Some(m) = expander.on_char(ch, app, locked) {
                last = Some(m);
            }
        }
        last
    }

    #[test]
    fn snippet_launcher_boundaries_delimiters_and_exclusions() {
        let mut cfg = AeroCastConfig::parse_for_profile(
            "[snippets]\nauto-expand=true\nexpand-excluded-apps=['Other App']",
            OsProfile::LinuxX11,
        )
        .unwrap();
        let expander = AutoExpander::from_config(
            &cfg,
            OsProfile::LinuxX11,
            vec![
                ("sig".into(), "short".into()),
                (";sig".into(), "long".into()),
            ],
        );
        let app = editor_app();
        let matches =
            |q, cfg: &AeroCastConfig| expander.launcher_match(q, Some(&app), &cfg.snippets);
        assert_eq!(matches(";sig ", &cfg).as_deref(), Some("long"));
        assert!(matches(";sig", &cfg).is_none());
        assert!(matches("notes sig ", &cfg).is_none());
        cfg.snippets.word_boundary = "word".into();
        assert_eq!(matches("notes sig ", &cfg).as_deref(), Some("short"));
        assert!(matches("ésig ", &cfg).is_none());
        assert!(matches("_sig ", &cfg).is_none());
        cfg.snippets.word_boundary = "anywhere".into();
        assert_eq!(matches("ésig ", &cfg).as_deref(), Some("short"));
        assert!(
            expander
                .launcher_match("sig ", None, &cfg.snippets)
                .is_none()
        );
        for name in ["other app", "BitWarden"] {
            let excluded = FrontmostApp {
                name: name.into(),
                ..editor_app()
            };
            assert!(
                expander
                    .launcher_match("sig ", Some(&excluded), &cfg.snippets)
                    .is_none()
            );
        }
    }

    #[test]
    fn matches_at_start_whitespace_and_punctuation_boundaries_only() {
        let mut cfg = AeroCastConfig::default_for_profile(OsProfile::LinuxX11);
        cfg.snippets.auto_expand = true;
        let mut exp = AutoExpander::from_config(
            &cfg,
            OsProfile::LinuxX11,
            vec![
                (";addr".into(), "123 Main St".into()),
                ("sig".into(), "Best regards,".into()),
            ],
        );
        let app = editor_app();

        // Start of buffer
        let m = type_str(&mut exp, ";addr", Some(&app), false).expect("should match at start");
        assert_eq!(m.keyword, ";addr");
        assert_eq!(m.backspace_count, 5);
        assert_eq!(m.template, "123 Main St");

        // After whitespace
        let m =
            type_str(&mut exp, "hello ;addr", Some(&app), false).expect("should match after space");
        assert_eq!(m.keyword, ";addr");

        // After punctuation
        let m = type_str(&mut exp, "(;addr", Some(&app), false)
            .expect("should match after punctuation");
        assert_eq!(m.keyword, ";addr");

        // Rejected when attached to alphanumeric or underscore
        assert!(type_str(&mut exp, "foo;addr", Some(&app), false).is_none());
        exp.clear();
        assert!(type_str(&mut exp, "my_sig", Some(&app), false).is_none());
        exp.clear();
        assert!(type_str(&mut exp, "assign", Some(&app), false).is_none());
    }

    #[test]
    fn enforces_password_manager_exclusions_and_unknown_app_fail_closed() {
        let mut cfg = AeroCastConfig::default_for_profile(OsProfile::Macos);
        cfg.snippets.auto_expand = true;
        cfg.snippets.expand_excluded_apps.push("MyVaultApp".into());
        let mut exp = AutoExpander::from_config(
            &cfg,
            OsProfile::Macos,
            vec![(";em".into(), "alice@example.com".into())],
        );

        let one_password = FrontmostApp {
            pid: 100,
            process_start_time: 1,
            app_id: "com.1password.1password".into(),
            name: "1Password".into(),
        };
        assert!(type_str(&mut exp, ";em", Some(&one_password), false).is_none());

        let custom_vault = FrontmostApp {
            pid: 101,
            process_start_time: 1,
            app_id: "io.custom.vault".into(),
            name: "myvaultapp".into(),
        };
        assert!(type_str(&mut exp, ";em", Some(&custom_vault), false).is_none());

        // Unknown frontmost app fails closed and clears any buffered prefix
        let editor = editor_app();
        assert!(type_str(&mut exp, ";e", Some(&editor), false).is_none());
        assert!(exp.on_char('m', None, false).is_none());
        // Buffer was cleared when frontmost was None, so typing just 'm' back in editor won't trigger
        assert!(exp.on_char('m', Some(&editor), false).is_none());
    }

    #[test]
    fn session_lock_clears_buffer_and_pauses_expansion() {
        let mut cfg = AeroCastConfig::default_for_profile(OsProfile::LinuxWaylandLayerShell);
        cfg.snippets.auto_expand = true;
        let mut exp = AutoExpander::from_config(
            &cfg,
            OsProfile::LinuxWaylandLayerShell,
            vec![(";meet".into(), "https://meet.example".into())],
        );
        let app = editor_app();

        assert!(type_str(&mut exp, ";mee", Some(&app), false).is_none());
        // Session locks mid-keyword
        assert!(exp.on_char('t', Some(&app), true).is_none());
        // After unlock, previous half-typed buffer was zeroized
        assert!(exp.on_char('t', Some(&app), false).is_none());

        // Fresh typing after unlock succeeds (space separates from the prior 't')
        let m = type_str(&mut exp, " ;meet", Some(&app), false).expect("matches after unlock");
        assert_eq!(m.template, "https://meet.example");
    }

    #[test]
    fn backspace_control_keys_and_ring_buffer_cap_work() {
        let mut cfg = AeroCastConfig::default_for_profile(OsProfile::LinuxX11);
        cfg.snippets.auto_expand = true;
        let mut exp = AutoExpander::from_config(
            &cfg,
            OsProfile::LinuxX11,
            vec![(";addr".into(), "42 Elm St".into())],
        );
        let app = editor_app();

        // Typo corrected with Backspace (\x08) and DEL (\x7f)
        let m = type_str(&mut exp, ";adx\x08dy\x7fr", Some(&app), false)
            .expect("backspace editing should allow match");
        assert_eq!(m.keyword, ";addr");

        // Enter / Tab / Escape clear buffer
        for reset in ['\n', '\r', '\t', '\x1b'] {
            assert!(type_str(&mut exp, ";add", Some(&app), false).is_none());
            assert!(exp.on_char(reset, Some(&app), false).is_none());
            assert!(exp.on_char('r', Some(&app), false).is_none());
        }

        // More than 64 chars typed before keyword still matches after space
        let long_prefix = format!("{} ;addr", "a".repeat(80));
        let m = type_str(&mut exp, &long_prefix, Some(&app), false)
            .expect("ring buffer preserves recent suffix");
        assert_eq!(m.keyword, ";addr");
    }

    #[test]
    fn expands_date_offset_selection_clipboard_and_cursor() {
        let mut cfg = AeroCastConfig::default_for_profile(OsProfile::Macos);
        cfg.snippets.auto_expand = true;
        let exp = AutoExpander::from_config(
            &cfg,
            OsProfile::Macos,
            vec![(
                ";due".into(),
                "Due {date +7d} — {selection} ({clipboard}){cursor}!".into(),
            )],
        );
        let matched = MatchedSnippet {
            keyword: ";due".into(),
            backspace_count: 4,
            template: "Due {date +7d} — {selection} ({clipboard}){cursor}!".into(),
        };
        let now: DateTime = "2026-03-01T09:30:00".parse().unwrap();
        let expanded = exp
            .expand_matched_at(&matched, Some("ticket-9"), Some("Ship release"), now)
            .expect("expansion should succeed");
        assert_eq!(expanded.text, "Due 2026-03-08 — Ship release (ticket-9)!");
        assert_eq!(expanded.cursor_left, 1);
    }
}
