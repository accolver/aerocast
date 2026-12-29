//! Local Coda bookmarks. Access depends on the active browser session.
use crate::*;

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

pub enum Target<'a> {
    Document { doc_id: &'a str },
    Page { doc_id: &'a str, segment: &'a str },
}

fn valid_component(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// Build a browser action from selected bookmark fields, never a pasted URL.
pub fn shortcut(target: Target<'_>, title: &str) -> Result<(Display, Action)> {
    let (doc_id, page) = match target {
        Target::Document { doc_id } => (doc_id, None),
        Target::Page { doc_id, segment } => (doc_id, Some(segment)),
    };
    if !valid_component(doc_id)
        || title.len() > 256
        || title.trim().is_empty()
        || title.chars().any(|c| {
            c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
    {
        return Err(Error::Invalid);
    }

    let mut link = format!("https://docs.superhuman.com/d/_d{doc_id}");
    let kind = if let Some(segment) = page {
        // The browser slug is distinct from the API's canvas-… page ID.
        let (_, suffix) = segment.rsplit_once("_s").ok_or(Error::Invalid)?;
        if !valid_component(segment) || suffix.is_empty() {
            return Err(Error::Invalid);
        }
        link.push('/');
        link.push_str(segment);
        "page"
    } else {
        "document"
    };
    Ok((
        Display {
            title: title.trim().to_owned(),
            detail: format!("Coda {kind} · Open in app · Local shortcut"),
        },
        Action::Open(link),
    ))
}
