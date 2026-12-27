//! A prefixed root provider can expose an `open` command to focus its catalog.
//! Keep the existing query ticket, selection, action and frecency machinery.
use super::*;
use cast_plugin_api::CommandMode;

impl LauncherState {
    fn catalog_scopes(&self) -> impl Iterator<Item = (StableCommandKey, &str)> {
        self.plugins.iter().flat_map(move |plugin| {
            let id = &plugin.manifest.id;
            plugin.manifest.commands.iter().filter_map(move |cmd| {
                if cmd.mode != CommandMode::RootItemProvider || !id.is_builtin() {
                    return None;
                }
                let default = cmd.prefix.as_deref()?;
                let prefix = self
                    .config
                    .plugin_overrides
                    .get(id.as_str())
                    .and_then(|o| o.prefix.as_deref())
                    .filter(|p| !p.is_empty() && !p.contains(char::is_whitespace))
                    .unwrap_or(default);
                let key = StableCommandKey::new(id.as_str(), &cmd.id);
                let entry = &self.entries[*self.by_key.get(&key)?];
                entry
                    .actions
                    .iter()
                    .any(|a| a.id.0 == "open" && !a.destructive)
                    .then_some((key, prefix))
            })
        })
    }

    pub(super) fn catalog_prefix(&self, key: &StableCommandKey) -> Option<&str> {
        self.catalog_scopes()
            .find_map(|(k, p)| (&k == key).then_some(p))
    }

    pub(super) fn scope<'a>(&self, query: &'a str) -> Option<(StableCommandKey, &'a str)> {
        let (head, rest) = query.trim_start().split_once(char::is_whitespace)?;
        self.catalog_scopes()
            .find_map(|(k, p)| head.eq_ignore_ascii_case(p).then_some((k, rest.trim())))
    }
}

pub(super) struct PickerFilter<'a> {
    query: &'a str,
    terms: Vec<&'a str>,
    active: Option<StableCommandKey>,
    pickers: Vec<StableCommandKey>,
}

impl<'a> PickerFilter<'a> {
    pub(super) fn new(
        state: &LauncherState,
        query: &'a str,
        active: Option<StableCommandKey>,
    ) -> Self {
        let mut terms = Vec::new();
        let mut pickers = Vec::new();
        if active.is_some() {
            terms.extend(query.split_whitespace().take(33));
        } else {
            pickers.extend(state.catalog_scopes().map(|(key, _)| key));
        }
        Self {
            query,
            terms,
            active,
            pickers,
        }
    }

    fn child(key: &StableCommandKey, entry: &CatalogEntry) -> bool {
        key.plugin_id() == Some(entry.plugin_id.as_str()) && *key != entry.stable_key
    }

    pub(super) fn includes(&self, entry: &CatalogEntry) -> bool {
        self.active.as_ref().is_none_or(|k| Self::child(k, entry))
    }

    pub(super) fn handles(&self, entry: &CatalogEntry) -> bool {
        self.active.is_some() || self.pickers.iter().any(|k| Self::child(k, entry))
    }

    /// Outside a picker, allow direct hits without flooding the empty root
    /// or fuzzy-scoring thousands of annotations on every keystroke.
    pub(super) fn score(&self, title: &str, entry: &CatalogEntry) -> Option<i64> {
        if self.active.is_none() {
            return (!self.query.is_empty()
                && entry
                    .keywords
                    .iter()
                    .any(|kw| kw.eq_ignore_ascii_case(self.query)))
            .then_some(1);
        }
        if self.terms.len() > 32 || self.query.len() > 1024 {
            return None;
        }
        if entry
            .subtitle
            .as_ref()
            .is_some_and(|s| s.eq_ignore_ascii_case(self.query))
        {
            return Some(100);
        }
        // AND terms across fields. Exact annotations beat substrings;
        // ties use the ordinary decayed usage score.
        self.terms.iter().try_fold(0, |score, &term| {
            if entry
                .keywords
                .iter()
                .any(|kw| kw.eq_ignore_ascii_case(term))
            {
                Some(score + 2)
            } else if title.contains(term) || entry.keywords.iter().any(|kw| kw.contains(term)) {
                Some(score + 1)
            } else {
                None
            }
        })
    }
}
