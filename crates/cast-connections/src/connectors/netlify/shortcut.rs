//! Local Netlify Deploys bookmark, independent of account connections.
use crate::*;

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

/// A user-selected project name, never a custom domain or preview URL.
pub struct ProjectName<'a>(&'a str);

impl<'a> TryFrom<&'a str> for ProjectName<'a> {
    type Error = Error;

    fn try_from(name: &'a str) -> Result<Self> {
        if !(1..=63).contains(&name.len())
            || name.starts_with('-')
            || name.ends_with('-')
            || !name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(Error::Invalid);
        }
        Ok(Self(name))
    }
}

pub fn shortcut(ProjectName(name): ProjectName<'_>) -> (Display, Action) {
    (
        Display {
            title: format!("Netlify deploys for {name}"),
            detail: "Open in app · Uses your browser session".into(),
        },
        Action::Open(format!("https://app.netlify.com/projects/{name}/deploys")),
    )
}
