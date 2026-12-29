//! Local bookmarks only. Notion handles access in the active browser session.
use crate::*;

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

#[derive(Clone, Copy)]
pub enum Kind {
    Page,
    Database,
}

/// Supply a local label and the compact object ID, never a URL or search text.
pub fn shortcut(kind: Kind, title: &str, id: &str) -> Result<(Display, Action)> {
    if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::Invalid);
    }
    let id = u128::from_str_radix(id, 16).map_err(|_| Error::Invalid)?;
    if id == 0
        || title.len() > 256
        || title.trim().is_empty()
        || title.chars().any(|c| {
            c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
    {
        return Err(Error::Invalid);
    }
    let object = match kind {
        Kind::Page => "page",
        Kind::Database => "database",
    };
    Ok((
        Display {
            title: title.trim().to_owned(),
            detail: format!("Notion {object} · Open in app · Local shortcut"),
        },
        Action::Open(format!("https://www.notion.so/{id:032x}")),
    ))
}
