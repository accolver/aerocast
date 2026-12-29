//! Local file adapter. Do not register as an OAuth connector.

use serde::Deserialize;

pub const TITLE: &str = "Asana My Tasks (local JSON export)";
pub const MAX_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum ImportError {
    TooLarge,
    InvalidExport,
}

#[derive(Deserialize)]
struct Export {
    data: Vec<Task>,
}

#[derive(Deserialize)]
pub struct Task {
    pub name: String,
    pub completed: Option<bool>,
}

/// One explicitly selected file. No shared index or inferred account identity.
pub struct Snapshot(Vec<Task>);

impl Snapshot {
    pub fn import(bytes: &[u8]) -> Result<Self, ImportError> {
        if bytes.len() > MAX_BYTES {
            return Err(ImportError::TooLarge);
        }
        let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
        let tasks = if bytes.trim_ascii_start().starts_with(b"[") {
            serde_json::from_slice(bytes)
        } else {
            serde_json::from_slice::<Export>(bytes).map(|export| export.data)
        }
        .map_err(|_| ImportError::InvalidExport)?;
        if tasks.iter().any(|task| {
            task.name.trim().is_empty()
                || task.name.len() > 4096
                || task.name.chars().any(char::is_control)
        }) {
            return Err(ImportError::InvalidExport);
        }
        Ok(Self(tasks))
    }

    /// Filter before limiting so later matches are reachable by refining the query.
    pub fn find(&self, query: &str) -> Vec<&Task> {
        let needle = query.trim().to_lowercase();
        self.0
            .iter()
            .filter(|task| needle.is_empty() || task.name.to_lowercase().contains(&needle))
            .take(50)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn searches_only_names_in_the_selected_snapshot() {
        let first = json!({"data": [
            {"name":"Review résumé", "completed":false, "permalink_url":"https://evil.invalid/"},
            {"name":"Ship", "completed":true, "notes":"résumé"}
        ]});
        let a = Snapshot::import(first.to_string().as_bytes()).unwrap();
        let b = Snapshot::import(br#"[{"name":"Personal"}]"#).unwrap();
        let found = a.find(" RÉSUMÉ ");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "Review résumé");
        assert_eq!(found[0].completed, Some(false));
        assert!(a.find("evil").is_empty());
        assert!(b.find("review").is_empty());
        assert_eq!(b.find("")[0].completed, None);
    }

    #[test]
    fn limits_results_after_matching() {
        let mut rows = vec![json!({"name":"Routine"}); 50];
        rows.push(json!({"name":"Last"}));
        let snapshot = Snapshot::import(&serde_json::to_vec(&rows).unwrap()).unwrap();
        assert_eq!(snapshot.find("").len(), 50);
        assert_eq!(snapshot.find("last")[0].name, "Last");
    }

    #[test]
    fn empty_is_valid_but_malformed_or_oversize_input_fails_closed() {
        let empty = Snapshot::import(br#"{"data":[]}"#).unwrap();
        assert!(empty.find("").is_empty());
        for input in ["{", "{}", "[{}]", r#"[{"name":"ok"},{"name":"\n"}]"#] {
            assert_eq!(
                Snapshot::import(input.as_bytes()).err(),
                Some(ImportError::InvalidExport)
            );
        }
        assert_eq!(
            Snapshot::import(&vec![0; MAX_BYTES + 1]).err(),
            Some(ImportError::TooLarge)
        );
    }
}
