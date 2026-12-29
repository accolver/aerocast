use crate::*;
use serde::Deserialize;

#[cfg(test)]
mod tests;

const API: &str = "https://www.googleapis.com";
const SPACE: &str = "drive";
const ABOUT: Operation = Operation {
    name: "about",
    phase: Phase::Discover,
    origin: API,
    path: "/drive/v3/about",
    query: &["fields=user(me)"],
};
const RECENT: Operation = Operation {
    name: "recent",
    phase: Phase::Fetch,
    origin: API,
    path: "/drive/v3/files",
    query: &[
        "spaces={resource}",
        "corpora=user",
        "q=trashed = false and mimeType != 'application/vnd.google-apps.folder' and mimeType != 'application/vnd.google-apps.shortcut'",
        "orderBy=modifiedTime desc",
        "fields=nextPageToken,files(id,name,mimeType,modifiedTime,webViewLink)",
        "pageSize",
        "pageToken",
    ],
};

struct GoogleDrive;

pub fn connector() -> impl Connector {
    GoogleDrive
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileList {
    files: Vec<File>,
    next_page_token: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct File {
    id: String,
    name: String,
    mime_type: String,
    modified_time: String,
    web_view_link: Option<String>,
}

struct Recent {
    name: String,
    kind: &'static str,
    modified: jiff::Timestamp,
    link: Option<String>,
}

impl File {
    fn into_recent(self) -> Result<Recent> {
        if self.id.is_empty()
            || !self
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            || self.name.trim().is_empty()
            || self.name.chars().any(char::is_control)
        {
            return Err(Error::Invalid);
        }
        // Match the exact object returned by this grant. Never follow an account
        // index, arbitrary query, shortcut, download or redirect from metadata.
        let id = &self.id;
        let (kind, viewer) = match self.mime_type.as_str() {
            "application/vnd.google-apps.document" => (
                "Doc",
                format!("https://docs.google.com/document/d/{id}/edit"),
            ),
            "application/vnd.google-apps.spreadsheet" => (
                "Sheet",
                format!("https://docs.google.com/spreadsheets/d/{id}/edit"),
            ),
            "application/vnd.google-apps.presentation" => (
                "Slides",
                format!("https://docs.google.com/presentation/d/{id}/edit"),
            ),
            "" | "application/vnd.google-apps.folder" | "application/vnd.google-apps.shortcut" => {
                return Err(Error::Invalid);
            }
            _ => ("File", format!("https://drive.google.com/file/d/{id}/view")),
        };
        let link = self.web_view_link.as_deref().and_then(|url| {
            (url.strip_suffix("?usp=drivesdk").unwrap_or(url) == viewer).then_some(viewer)
        });
        Ok(Recent {
            name: self.name,
            kind,
            modified: self.modified_time.parse().map_err(|_| Error::Invalid)?,
            link,
        })
    }
}

fn valid_token(value: &str) -> bool {
    (1..=8192).contains(&value.len())
        && !value.contains("://")
        && value.bytes().all(|b| b.is_ascii_graphic())
}

impl Connector for GoogleDrive {
    type Record = Recent;

    fn definition(&self) -> Definition {
        Definition {
            id: "google.drive",
            version: 1,
            provider: "google",
            title: "Google Drive",
            permission: "Read metadata for all files you can access in Drive, not their contents. Show up to 50 recently modified files.",
            scopes: &["https://www.googleapis.com/auth/drive.metadata.readonly"],
            links: &["https://docs.google.com", "https://drive.google.com"],
            operations: &[ABOUT, RECENT],
        }
    }

    fn discover(&self, c: &mut dyn Client, cursor: Option<&str>) -> Result<Page<Resource>> {
        c.check()?;
        if cursor.is_some() {
            return Err(Error::Invalid);
        }
        let about = c.get(ABOUT.name, &[])?;
        c.check()?;
        if about["user"]["me"] != true {
            return Err(Error::Invalid);
        }
        Ok(Page {
            items: vec![Resource {
                id: SPACE.into(),
                label: "Recently modified Drive files".into(),
            }],
            next: None,
        })
    }

    fn fetch(
        &self,
        c: &mut dyn Client,
        resource: &str,
        bounds: Bounds,
        cursor: Option<&str>,
    ) -> Result<Page<Recent>> {
        c.check()?;
        if resource != SPACE {
            return Err(Error::Denied);
        }
        let limit = bounds.remaining.min(50);
        if limit == 0 {
            return Ok(Page {
                items: vec![],
                next: None,
            });
        }
        let size = limit.to_string();
        let mut args = vec![("pageSize", size.as_str())];
        if let Some(token) = cursor {
            if !valid_token(token) {
                return Err(Error::Invalid);
            }
            args.push(("pageToken", token));
        }
        let data = c.get(RECENT.name, &args)?;
        c.check()?;
        let list: FileList = serde_json::from_value(data).map_err(|_| Error::Invalid)?;
        let next = list.next_page_token;
        if next
            .as_deref()
            .is_some_and(|t| !valid_token(t) || Some(t) == cursor)
        {
            return Err(Error::Invalid);
        }
        let items = list
            .files
            .into_iter()
            .take(limit)
            .map(File::into_recent)
            .collect::<Result<_>>()?;
        Ok(Page { items, next })
    }

    fn present(&self, record: &Recent) -> Display {
        Display {
            title: record.name.clone(),
            detail: format!(
                "{} · Modified {}",
                record.kind,
                record.modified.strftime("%Y-%m-%d %H:%M UTC")
            ),
        }
    }

    fn act(&self, record: &Recent) -> Action {
        record.link.clone().map_or(Action::None, Action::Open)
    }
}
