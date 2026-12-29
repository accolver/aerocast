use crate::*;
use serde::Deserialize;

#[cfg(test)]
mod tests;

const API: &str = "https://chat.googleapis.com";

struct GoogleChat;

pub fn connector() -> impl Connector {
    GoogleChat
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SpaceList {
    // Google can omit an empty repeated field, even on an intermediate page.
    #[serde(default)]
    spaces: Vec<Space>,
    #[serde(default)]
    next_page_token: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Space {
    name: String,
    display_name: String,
    space_type: String,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 1024
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

impl Space {
    fn resource(self) -> Result<Resource> {
        let id = self.name.strip_prefix("spaces/").ok_or(Error::Invalid)?;
        if self.space_type != "SPACE"
            || !valid_id(id)
            || self.display_name.trim().is_empty()
            || self.display_name.chars().any(char::is_control)
        {
            return Err(Error::Invalid);
        }
        Ok(Resource {
            id: id.into(),
            label: self.display_name,
        })
    }
}

impl Connector for GoogleChat {
    type Record = Resource;

    fn definition(&self) -> Definition {
        Definition {
            id: "google.chat",
            version: 1,
            provider: "google",
            title: "Google Chat spaces",
            permission: "Read details of all your Google Chat conversations and spaces. Only selected named spaces appear here. No message access.",
            scopes: &["https://www.googleapis.com/auth/chat.spaces.readonly"],
            links: &[],
            operations: &[
                Operation {
                    name: "spaces",
                    phase: Phase::Discover,
                    origin: API,
                    path: "/v1/spaces",
                    query: &[
                        "filter=spaceType = \"SPACE\"",
                        "fields=spaces(name,displayName,spaceType),nextPageToken",
                        "pageSize=50",
                        "pageToken",
                    ],
                },
                Operation {
                    name: "space",
                    phase: Phase::Fetch,
                    origin: API,
                    path: "/v1/spaces/{resource}",
                    query: &["fields=name,displayName,spaceType"],
                },
            ],
        }
    }

    fn discover(&self, c: &mut dyn Client, cursor: Option<&str>) -> Result<Page<Resource>> {
        c.check()?;
        let data = match cursor {
            Some(token) => c.get("spaces", &[("pageToken", token)])?,
            None => c.get("spaces", &[])?,
        };
        c.check()?;
        let page: SpaceList = serde_json::from_value(data).map_err(|_| Error::Invalid)?;
        let token = page.next_page_token;
        if page.spaces.len() > 50
            || token.len() > 8192
            || token.contains("://")
            || token.chars().any(char::is_control)
            || cursor == Some(token.as_str())
        {
            return Err(Error::Invalid);
        }
        Ok(Page {
            items: page
                .spaces
                .into_iter()
                .map(Space::resource)
                .collect::<Result<_>>()?,
            next: (!token.is_empty()).then_some(token),
        })
    }

    fn fetch(
        &self,
        c: &mut dyn Client,
        resource: &str,
        bounds: Bounds,
        cursor: Option<&str>,
    ) -> Result<Page<Resource>> {
        c.check()?;
        if cursor.is_some() || !valid_id(resource) {
            return Err(Error::Invalid);
        }
        if bounds.remaining == 0 {
            return Ok(Page {
                items: vec![],
                next: None,
            });
        }
        let data = c.get("space", &[])?;
        c.check()?;
        let space: Space = serde_json::from_value(data).map_err(|_| Error::Invalid)?;
        let item = space.resource()?;
        if item.id != resource {
            return Err(Error::Invalid);
        }
        Ok(Page {
            items: vec![item],
            next: None,
        })
    }

    fn present(&self, record: &Resource) -> Display {
        Display {
            title: record.label.clone(),
            detail: "Google Chat space".into(),
        }
    }

    fn act(&self, _: &Resource) -> Action {
        // A shared space ID cannot bind the browser session to the current grant.
        Action::None
    }
}
