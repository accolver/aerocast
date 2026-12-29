//! Local file bookmarks, independent of account discovery.
use crate::*;

pub enum File<'a> {
    Design(&'a str),
    FigJam(&'a str),
}

/// Pass a saved file key from the selected local project, never a share URL.
pub fn shortcut(file: File<'_>, label: &str) -> Result<(Display, Action)> {
    let (path, kind, key) = match file {
        File::Design(key) => ("design", "Figma Design", key),
        File::FigJam(key) => ("board", "FigJam", key),
    };
    if !(1..=128).contains(&key.len())
        || !key.bytes().all(|b| b.is_ascii_alphanumeric())
        || label.len() > 256
        || label.trim().is_empty()
        || label.chars().any(|c| {
            c.is_control()
                || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
    {
        return Err(Error::Invalid);
    }

    Ok((
        Display {
            title: label.trim().to_owned(),
            detail: format!("Open in app · {kind} · Browser account"),
        },
        Action::Open(format!("https://www.figma.com/{path}/{key}")),
    ))
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
