//! Local bookmarks only. No Evernote account, discovery, or network access.

pub const ACTION_LABEL: &str = "Open in Evernote (web)";

pub struct Shortcut {
    notebook: String,
    title: String,
    target: String,
}

impl Shortcut {
    /// Labels are supplied locally; the link does not identify a notebook.
    pub fn new(notebook: &str, title: &str, link: &str) -> Option<Self> {
        let label =
            |s: &str| !s.trim().is_empty() && s.len() <= 512 && !s.chars().any(char::is_control);
        if !label(notebook) || !label(title) || link.len() > 160 {
            return None;
        }

        // Accept only the non-public Note Link grammar, never a share token
        // or an arbitrary URL. Rebuild the destination from validated fields.
        let mut path = link
            .strip_prefix("https://www.evernote.com/shard/")?
            .split('/');
        let shard = path.next()?.strip_prefix('s')?;
        if path.next()? != "nl" {
            return None;
        }
        let owner = path.next()?;
        let guid = path.next()?;
        if !matches!(path.next(), None | Some("")) || path.next().is_some() {
            return None;
        }
        for id in [shard, owner] {
            if id.is_empty() || id.len() > 20 || !id.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
        }
        if guid.len() != 36
            || !guid.bytes().enumerate().all(|(i, b)| match i {
                8 | 13 | 18 | 23 => b == b'-',
                _ => b.is_ascii_hexdigit(),
            })
        {
            return None;
        }
        Some(Self {
            notebook: notebook.trim().into(),
            title: title.trim().into(),
            target: format!("https://www.evernote.com/shard/s{shard}/nl/{owner}/{guid}/"),
        })
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    /// For explicit activation only. Evernote checks the browser session.
    pub fn target(&self) -> &str {
        &self.target
    }
}

/// Pass only the current local profile's shortcuts.
pub fn find<'a>(
    shortcuts: &'a [Shortcut],
    notebook: &str,
    query: &str,
    remaining: usize,
) -> Vec<&'a Shortcut> {
    let needle = query.trim().to_lowercase();
    shortcuts
        .iter()
        .filter(|s| s.notebook == notebook && s.title.to_lowercase().contains(&needle))
        .take(remaining.min(50))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOTE: &str =
        "https://www.evernote.com/shard/s3/nl/42/01234567-89ab-cdef-0123-456789abcdef/";

    #[test]
    fn selected_group_and_budget_only() {
        let other = NOTE.replace("/42/", "/73/");
        let notes = [
            Shortcut::new("Home", "Résumé", &other).unwrap(),
            Shortcut::new("Work", "Résumé", NOTE.trim_end_matches('/')).unwrap(),
            Shortcut::new("Work", "Résumé draft", &other).unwrap(),
        ];
        let found = find(&notes, "Work", " RÉSU ", 1);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].title(), "Résumé");
        assert_eq!(found[0].target(), NOTE);
        assert_eq!(find(&notes, "Home", "", 1)[0].target(), other);
        assert!(find(&notes, "Work", "", 0).is_empty());
        assert!(find(&notes, "Work", "missing", 50).is_empty());
        assert!(find(&[], "Work", "", 50).is_empty());
    }

    #[test]
    fn rejects_untrusted_targets_and_labels() {
        for link in [
            NOTE.replace(".com/", ".com@evil.invalid/"),
            NOTE.replace("/nl/", "/sh/"),
            NOTE.replace("s3/", "s../"),
            NOTE.replace("/42/", "/%2f/"),
            NOTE.replace("89ab", "89ag"),
            format!("{NOTE}?redirect=elsewhere"),
            format!("{NOTE}#token"),
            format!("{NOTE}../login"),
        ] {
            assert!(Shortcut::new("Work", "Note", &link).is_none());
        }
        assert!(Shortcut::new(" ", "Note", NOTE).is_none());
        assert!(Shortcut::new("Work", "Note\nOther", NOTE).is_none());
    }
}
