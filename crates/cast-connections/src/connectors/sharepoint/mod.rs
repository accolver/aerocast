//! Open selected SharePoint sites and their document libraries.
use crate::*;
use serde::Deserialize;

const GRAPH: &str = "https://graph.microsoft.com";
const ORIGIN: &str = match option_env!("AEROCAST_SHAREPOINT_ORIGIN") {
    Some(origin) => origin,
    None => "",
};
const FOLLOWED: Operation = Operation {
    name: "followed_sites",
    phase: Phase::Discover,
    origin: GRAPH,
    path: "/v1.0/me/followedSites",
    query: &["$select=id,displayName,webUrl", "$skiptoken"],
};
const SITE: Operation = Operation {
    name: "site",
    phase: Phase::Fetch,
    origin: GRAPH,
    path: "/v1.0/sites/{resource}",
    query: &["$select=id,displayName,webUrl"],
};
const LIBRARIES: Operation = Operation {
    name: "libraries",
    phase: Phase::Fetch,
    origin: GRAPH,
    path: "/v1.0/sites/{resource}/drives",
    query: &["$select=name,driveType,webUrl", "$skiptoken"],
};

struct SharePoint {
    origins: &'static [&'static str],
}

pub fn connector() -> impl Connector {
    SharePoint { origins: &[ORIGIN] }
}

#[derive(Deserialize)]
struct Collection<T> {
    value: Vec<T>,
    #[serde(rename = "@odata.nextLink")]
    next: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Site {
    id: String,
    display_name: String,
    web_url: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Drive {
    name: String,
    drive_type: String,
    web_url: String,
}

struct Destination {
    title: String,
    detail: String,
    url: String,
}

fn guid(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

fn site_host(id: &str) -> Result<&str> {
    let mut parts = id.split(',');
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(host), Some(site), Some(web), None) if guid(site) && guid(web) => Ok(host),
        _ => Err(Error::Invalid),
    }
}

fn label(value: &str) -> Result<&str> {
    if value.trim().is_empty() || value.chars().any(char::is_control) {
        return Err(Error::Invalid);
    }
    Ok(value)
}

// Check raw segments before any URL parser can normalize dot segments or slashes.
fn slug(raw: &str) -> bool {
    let name = raw.replace("%20", " ");
    !name.is_empty()
        && name.trim() == name
        && !name.starts_with('_')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" -_".contains(&b))
        && !matches!(
            name.to_ascii_lowercase().as_str(),
            "login" | "signin" | "redirect" | "logout" | "forms"
        )
}

impl SharePoint {
    fn host(&self) -> Result<&str> {
        let host = self.origins[0]
            .strip_prefix("https://")
            .ok_or(Error::Unsupported)?;
        let tenant = host
            .strip_suffix(".sharepoint.com")
            .ok_or(Error::Unsupported)?;
        if tenant.is_empty()
            || tenant.len() > 63
            || tenant.starts_with('-')
            || tenant.ends_with('-')
            || tenant.ends_with("-my")
            || !tenant
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(Error::Unsupported);
        }
        Ok(host)
    }

    fn site_url<'a>(&self, site: &'a Site) -> Result<&'a str> {
        label(&site.display_name)?;
        let url = site.web_url.strip_suffix('/').unwrap_or(&site.web_url);
        let path = url.strip_prefix(self.origins[0]).ok_or(Error::Invalid)?;
        let name = path
            .strip_prefix("/sites/")
            .or_else(|| path.strip_prefix("/teams/"));
        if !name.is_some_and(slug) {
            return Err(Error::Invalid);
        }
        Ok(url)
    }
}

// Graph next links are data, never request destinations. Only replay the opaque
// token after checking the complete route and the operation's fixed field mask.
fn continuation(next: Option<String>, op: Operation, resource: &str) -> Result<Option<String>> {
    let Some(link) = next else { return Ok(None) };
    let path = op.path.replace("{resource}", resource);
    let (base, query) = link.split_once('?').ok_or(Error::Invalid)?;
    if base != format!("{GRAPH}{path}") || query.contains('#') || link.chars().any(char::is_control)
    {
        return Err(Error::Invalid);
    }
    let mut selected = false;
    let mut token = None;
    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        match key.as_ref() {
            "$select"
                if !selected && op.query[0].strip_prefix("$select=") == Some(value.as_ref()) =>
            {
                selected = true;
            }
            "$skiptoken" | "$skipToken"
                if token.is_none()
                    && !value.is_empty()
                    && value.len() <= 8192
                    && !value.contains("://")
                    && !value.chars().any(char::is_control) =>
            {
                token = Some(value.into_owned());
            }
            _ => return Err(Error::Invalid),
        }
    }
    if !selected || token.is_none() {
        return Err(Error::Invalid);
    }
    Ok(token)
}

fn collection<T: serde::de::DeserializeOwned>(
    c: &mut dyn Client,
    op: Operation,
    cursor: Option<&str>,
) -> Result<Collection<T>> {
    c.check()?;
    let args = cursor.map(|token| ("$skiptoken", token));
    serde_json::from_value(c.get(op.name, args.as_slice())?).map_err(|_| Error::Invalid)
}

impl Connector for SharePoint {
    type Record = Destination;

    fn definition(&self) -> Definition {
        Definition {
            id: "microsoft.sharepoint",
            version: 1,
            provider: "microsoft",
            title: "SharePoint sites and libraries",
            permission: "Read all sites, documents and list items you can access, including unselected sites. Show only selected sites and their library links.",
            scopes: &["Sites.Read.All"],
            operations: &[FOLLOWED, SITE, LIBRARIES],
            links: self.origins,
        }
    }

    fn discover(&self, c: &mut dyn Client, cursor: Option<&str>) -> Result<Page<Resource>> {
        let host = self.host()?;
        let page = collection::<Site>(c, FOLLOWED, cursor)?;
        let mut items = Vec::new();
        for site in page.value {
            if site_host(&site.id)? != host || self.site_url(&site).is_err() {
                continue;
            }
            items.push(Resource {
                id: site.id,
                label: site.display_name,
            });
        }
        Ok(Page {
            items,
            next: continuation(page.next, FOLLOWED, "")?,
        })
    }

    fn fetch(
        &self,
        c: &mut dyn Client,
        resource: &str,
        bounds: Bounds,
        cursor: Option<&str>,
    ) -> Result<Page<Destination>> {
        if site_host(resource)? != self.host()? {
            return Err(Error::Denied);
        }
        let mut items = Vec::new();
        if bounds.remaining == 0 {
            return Ok(Page { items, next: None });
        }
        c.check()?;
        let site: Site =
            serde_json::from_value(c.get(SITE.name, &[])?).map_err(|_| Error::Invalid)?;
        if site.id != resource {
            return Err(Error::Denied);
        }
        let root = self.site_url(&site)?;
        if cursor.is_none() {
            items.push(Destination {
                title: site.display_name.clone(),
                detail: "SharePoint site".into(),
                url: root.into(),
            });
            if items.len() == bounds.remaining {
                return Ok(Page { items, next: None });
            }
        }
        let page = collection::<Drive>(c, LIBRARIES, cursor)?;
        for drive in page.value {
            if items.len() == bounds.remaining {
                break;
            }
            if drive.drive_type != "documentLibrary" {
                continue;
            }
            let url = drive.web_url.strip_suffix('/').unwrap_or(&drive.web_url);
            if !url
                .strip_prefix(root)
                .and_then(|p| p.strip_prefix('/'))
                .is_some_and(slug)
            {
                continue;
            }
            items.push(Destination {
                title: label(&drive.name)?.into(),
                detail: format!("Document library · {}", site.display_name),
                url: url.into(),
            });
        }
        Ok(Page {
            items,
            next: continuation(page.next, LIBRARIES, resource)?,
        })
    }

    fn present(&self, row: &Destination) -> Display {
        Display {
            title: row.title.clone(),
            detail: row.detail.clone(),
        }
    }

    fn act(&self, row: &Destination) -> Action {
        Action::Open(row.url.clone())
    }
}

#[cfg(test)]
mod tests;
