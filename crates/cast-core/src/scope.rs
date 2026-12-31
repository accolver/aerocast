//! Prefixed root providers expose an `open` command to focus their catalog.
//! Only scoped searches scan child rows. Ordinary queries use exact postings.
use super::*;
use cast_plugin_api::CommandMode;

// Use the same spelling for indexes, terms and subsequences. Lowercase one
// scalar at a time so a prefix doesn't depend on what follows it (Greek
// final sigma), and keep expansions such as İ and sharp S searchable.
pub(super) fn fold_char(c: char) -> impl Iterator<Item = char> {
    let sharp_s = matches!(c, 'ß' | 'ẞ');
    let c = match c {
        'ς' => 'σ',
        'ß' | 'ẞ' => 's',
        _ => c,
    };
    c.to_lowercase().chain(sharp_s.then_some('s'))
}

pub(super) fn fold(text: &str) -> String {
    if text.is_ascii() {
        text.to_ascii_lowercase()
    } else {
        text.chars().flat_map(fold_char).collect()
    }
}

// `query` is already folded. Avoid allocating in the per-row ASCII paths.
pub(super) fn equals(text: &str, query: &str) -> bool {
    text.eq_ignore_ascii_case(query)
        || (!text.is_ascii() && text.chars().flat_map(fold_char).eq(query.chars()))
}

pub(super) fn contains(text: &str, query: &str) -> bool {
    if text.is_ascii() {
        query.is_empty()
            || text
                .as_bytes()
                .windows(query.len())
                .any(|part| part.eq_ignore_ascii_case(query.as_bytes()))
    } else {
        fold(text).contains(query)
    }
}

pub(super) fn word_prefix(text: &str, query: &str) -> bool {
    if text.is_ascii() {
        text.split_ascii_whitespace().any(|word| {
            word.as_bytes()
                .get(..query.len())
                .is_some_and(|part| part.eq_ignore_ascii_case(query.as_bytes()))
        })
    } else {
        fold(text)
            .split_whitespace()
            .any(|word| word.starts_with(query))
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct SearchIndex {
    root: Vec<EntryId>,
    app_verbs: HashMap<EntryId, String>,
    pickers: BTreeMap<PluginId, Picker>,
}

#[derive(Debug, Clone)]
struct Picker {
    command: StableCommandKey,
    prefix: String,
    rows: Vec<EntryId>,
    exact: HashMap<String, Vec<EntryId>>,
}

impl LauncherState {
    fn picker_command(&self, id: &PluginId) -> Option<(StableCommandKey, String)> {
        if !id.is_builtin() {
            return None;
        }
        self.plugins
            .get(id)?
            .manifest
            .commands
            .iter()
            .find_map(|cmd| {
                if cmd.mode != CommandMode::RootItemProvider {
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
                    .then(|| (key, prefix.into()))
            })
    }

    pub(super) fn index_provider(&mut self, id: &PluginId, ids: Vec<EntryId>) {
        // Entries belonging to the previous revision have already been removed.
        self.search_index
            .root
            .retain(|key| self.entries.contains_key(*key));
        self.search_index.pickers.remove(id);
        if id.as_str() == "builtin.apps" {
            // Keep verbs in root for Favorites, but index their searchable fields
            // separately so phrase keywords can match across word boundaries.
            self.search_index.app_verbs.clear();
            for &key in &ids {
                let entry = &self.entries[key];
                if entry.payload.contains_key("app_command") {
                    let mut text = entry.title.clone();
                    let app_name = entry.payload.get("app_name");
                    for field in app_name.into_iter().chain(&entry.keywords) {
                        text.push(' ');
                        text.push_str(field);
                    }
                    self.search_index.app_verbs.insert(key, fold(&text));
                }
            }
        }
        let Some((command, prefix)) = self.picker_command(id) else {
            self.search_index.root.extend(ids);
            return;
        };
        let mut picker = Picker {
            command,
            prefix,
            rows: Vec::new(),
            exact: HashMap::new(),
        };
        for key in ids {
            let entry = &self.entries[key];
            if entry.stable_key == picker.command {
                self.search_index.root.push(key);
                continue;
            }
            picker.rows.push(key);
            let alias = self.config.aliases.get(entry.stable_key.as_str());
            for term in entry
                .keywords
                .iter()
                .chain(alias)
                .map(String::as_str)
                .chain(literals(entry))
            {
                if !term.is_empty() {
                    let list = picker.exact.entry(fold(term)).or_default();
                    // All occurrences for this row are adjacent in each posting.
                    if list.last() != Some(&key) {
                        list.push(key);
                    }
                }
            }
        }
        self.search_index.pickers.insert(id.clone(), picker);
    }

    pub(super) fn catalog_prefix(&self, key: &StableCommandKey) -> Option<&str> {
        self.search_index
            .pickers
            .values()
            .find(|p| &p.command == key)
            .map(|p| p.prefix.as_str())
    }

    pub(super) fn scope<'a>(&self, query: &'a str) -> Option<(&PluginId, &'a str)> {
        let (head, rest) = query.trim_start().split_once(char::is_whitespace)?;
        self.search_index.pickers.iter().find_map(|(id, picker)| {
            let matches = if head.is_ascii() && picker.prefix.is_ascii() {
                head.eq_ignore_ascii_case(&picker.prefix)
            } else {
                fold(head) == fold(&picker.prefix)
            };
            matches.then_some((id, rest.trim()))
        })
    }
}

impl SearchIndex {
    pub(super) fn app_verb(&self, id: EntryId) -> Option<&str> {
        self.app_verbs.get(&id).map(String::as_str)
    }

    pub(super) fn candidates<'a>(
        &'a self,
        active: Option<&'a PluginId>,
        query: &'a str,
    ) -> impl Iterator<Item = (EntryId, bool)> + 'a {
        let root = if active.is_none() {
            self.root.as_slice()
        } else {
            &[]
        };
        let children = self
            .pickers
            .iter()
            .flat_map(move |(id, picker)| match active {
                Some(selected) if id == selected => picker.rows.as_slice(),
                Some(_) => &[],
                None => picker.exact.get(query).map_or(&[][..], Vec::as_slice),
            });
        root.iter()
            .map(|&id| (id, false))
            .chain(children.map(|&id| (id, true)))
    }
}

pub(super) fn app_verb_score(query: &str, terms: &[&str], text: &str) -> Option<i64> {
    if terms.len() > 32 || query.len() > 1024 {
        return None;
    }
    // Equivalent synonyms and word orders tie regardless of display title length.
    terms.iter().try_fold(0, |score, &term| {
        if text.split_whitespace().any(|word| word == term) {
            Some(score + 100)
        } else {
            text.contains(term).then_some(score + 50)
        }
    })
}

// Providers supply newline-separated literal spellings distinct from keywords.
fn literals(entry: &CatalogEntry) -> impl Iterator<Item = &str> {
    entry
        .payload
        .get("picker_exact")
        .into_iter()
        .flat_map(|s| s.lines())
}

pub(super) fn literal(entry: &CatalogEntry, query: &str) -> bool {
    !query.is_empty() && literals(entry).any(|s| equals(s, query))
}

pub(super) fn score(query: &str, terms: &[&str], title: &str, entry: &CatalogEntry) -> Option<i64> {
    if terms.len() > 32 || query.len() > 1024 {
        return None;
    }
    // AND terms across fields. Exact annotations beat substrings;
    // ties use the ordinary decayed usage score.
    terms.iter().try_fold(0, |score, &term| {
        if entry.keywords.iter().any(|kw| equals(kw, term)) {
            Some(score + 2)
        } else if title.contains(term) || entry.keywords.iter().any(|kw| contains(kw, term)) {
            Some(score + 1)
        } else {
            None
        }
    })
}
