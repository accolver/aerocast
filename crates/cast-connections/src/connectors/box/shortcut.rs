//! Local bookmarks. Box checks access in the browser on explicit activation.
use crate::*;

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

pub enum Target<'a> {
    Folder(&'a str),
    File(&'a str),
}

/// Use a saved object ID and local label, never a shared link or launcher query.
pub fn shortcut(target: Target<'_>, label: &str) -> Result<(Display, Action)> {
    let (kind, id) = match target {
        Target::Folder(id) => ("folder", id),
        Target::File(id) => ("file", id),
    };
    // Folder 0 is the current browser user's root, not a specific bookmark.
    if !(1..=20).contains(&id.len())
        || id.starts_with('0')
        || !id.bytes().all(|b| b.is_ascii_digit())
        || label.len() > 256
        || label.trim().is_empty()
        || label.chars().any(|c| {
            c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
    {
        return Err(Error::Invalid);
    }
    Ok((
        Display {
            title: label.trim().to_owned(),
            detail: format!("Open in Box · Local {kind} shortcut · Browser account"),
        },
        Action::Open(format!("https://app.box.com/{kind}/{id}")),
    ))
}
