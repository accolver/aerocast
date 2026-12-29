//! Local board bookmarks. Miro checks access in the active browser session.
use crate::*;

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

/// Supply a local title and the literal ID after `/app/board/`, never a share URL.
pub fn shortcut(title: &str, board_id: &str) -> Result<(Display, Action)> {
    // Support the padded board ID form in Miro's direct-link examples.
    let key = board_id.strip_suffix('=').ok_or(Error::Invalid)?;
    if key.len() != 11
        || !key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        || title.len() > 256
        || title.trim().is_empty()
        || title.chars().any(|c| {
            c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
    {
        return Err(Error::Invalid);
    }

    Ok((
        Display {
            title: title.trim().to_owned(),
            detail: "Miro board · Open in app · Local shortcut".into(),
        },
        Action::Open(format!("https://miro.com/app/board/{board_id}/")),
    ))
}
