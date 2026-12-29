//! Local Grafana dashboard bookmarks, outside the OAuth registry.
use crate::*;
use std::num::NonZeroU32;

/// Supply from trusted local policy, independently of the bookmarked link.
pub struct ApprovedInstance<'a> {
    origin: &'a str,
    org: NonZeroU32,
}

impl<'a> ApprovedInstance<'a> {
    pub fn new(origin: &'a str, org: NonZeroU32) -> Result<Self> {
        let parsed = url::Url::parse(origin).map_err(|_| Error::Invalid)?;
        if parsed.scheme() != "https" || parsed.origin().ascii_serialization() != origin {
            return Err(Error::Invalid);
        }
        Ok(Self { origin, org })
    }
}

/// Accept only the canonical dashboard route, before any URL normalization.
pub fn shortcut(instance: &ApprovedInstance<'_>, bookmark: &str) -> Result<(Display, Action)> {
    let ApprovedInstance { origin, org } = *instance;
    let (uid, slug) = bookmark
        .strip_prefix(origin)
        .and_then(|rest| rest.strip_prefix("/d/"))
        .and_then(|path| path.strip_suffix(&format!("?orgId={org}")))
        .and_then(|path| path.split_once('/'))
        .ok_or(Error::Invalid)?;
    if !segment(uid, 40) || !segment(slug, 200) {
        return Err(Error::Invalid);
    }

    Ok((
        Display {
            title: format!("Grafana · {slug}"),
            detail: format!("Open in app · {origin} · Org {org} · {uid}"),
        },
        Action::Open(format!("{origin}/d/{uid}/{slug}?orgId={org}")),
    ))
}

fn segment(value: &str, max: usize) -> bool {
    (1..=max).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
