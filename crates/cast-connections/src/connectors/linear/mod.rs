//! Fixed read operations. Activation requires the broker's Linear POST policy.
use crate::*;
use serde::Deserialize;
use serde_json::Value;

struct Linear;

pub fn connector() -> impl Connector {
    Linear
}

const VIEWER: &str = "query=query AeroCastViewer { viewer { id } }";
const ASSIGNED: &str = "query=query AeroCastAssigned($viewer: ID!, $first: Int!, $after: String) {
    viewer {
        id
        assignedIssues(first: $first, after: $after, filter: {assignee: {id: {eq: $viewer}}}) {
            nodes { identifier title }
            pageInfo { hasNextPage endCursor }
        }
    }
}";

#[derive(Deserialize)]
struct Viewer {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Assigned {
    id: String,
    assigned_issues: Issues,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Issues {
    nodes: Vec<Issue>,
    page_info: PageInfo,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}

#[derive(Deserialize)]
struct Issue {
    identifier: String,
    title: String,
}

fn viewer<T: serde::de::DeserializeOwned>(mut response: Value) -> Result<T> {
    // GraphQL can return partial data alongside errors, even on HTTP 200.
    if let Some(errors) = response.get("errors") {
        let errors = errors.as_array().ok_or(Error::Invalid)?;
        for error in errors {
            match error["extensions"]["code"].as_str() {
                Some("RATELIMITED") => return Err(Error::Limited),
                Some("UNAUTHENTICATED" | "AUTHENTICATION_ERROR") => return Err(Error::Reconnect),
                Some("FORBIDDEN") => return Err(Error::Denied),
                _ => {}
            }
        }
        if !errors.is_empty() {
            return Err(Error::Invalid);
        }
    }
    let data = response.pointer_mut("/data/viewer").ok_or(Error::Invalid)?;
    serde_json::from_value(data.take()).map_err(|_| Error::Invalid)
}

fn valid_cursor(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 8192
        && !value.contains("://")
        && value.bytes().all(|b| b.is_ascii_graphic())
}

impl Connector for Linear {
    type Record = Issue;

    fn definition(&self) -> Definition {
        Definition {
            id: "linear.issues",
            provider: "linear",
            version: 1,
            title: "Linear · Assigned issues",
            permission: "Linear grants read access to your account. AeroCast reads your user ID and the identifiers and titles of issues assigned to you.",
            scopes: &["read"],
            links: &[],
            operations: &[
                Operation {
                    name: "viewer",
                    phase: Phase::Discover,
                    origin: "https://api.linear.app",
                    path: "/graphql",
                    query: &[VIEWER],
                },
                Operation {
                    name: "assigned",
                    phase: Phase::Fetch,
                    origin: "https://api.linear.app",
                    path: "/graphql",
                    query: &[ASSIGNED, "viewer={resource}", "first", "after"],
                },
            ],
        }
    }

    fn discover(&self, c: &mut dyn Client, cursor: Option<&str>) -> Result<Page<Resource>> {
        c.check()?;
        if cursor.is_some() {
            return Err(Error::Invalid);
        }
        let Viewer { id } = viewer(c.get("viewer", &[])?)?;
        c.check()?;
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return Err(Error::Invalid);
        }
        Ok(Page {
            items: vec![Resource {
                id,
                label: "Assigned to me".into(),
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
    ) -> Result<Page<Issue>> {
        c.check()?;
        let limit = bounds.remaining.min(50);
        if limit == 0 || resource.is_empty() || cursor.is_some_and(|s| !valid_cursor(s)) {
            return Err(Error::Invalid);
        }
        let first = limit.to_string();
        let mut params = vec![("first", first.as_str())];
        if let Some(after) = cursor {
            params.push(("after", after));
        }
        let response = c.get("assigned", &params)?;
        c.check()?;
        let assigned: Assigned = viewer(response)?;
        if assigned.id != resource {
            return Err(Error::Denied);
        }
        let Issues { nodes, page_info } = assigned.assigned_issues;
        if nodes.len() > limit
            || nodes
                .iter()
                .any(|issue| issue.identifier.trim().is_empty() || issue.title.trim().is_empty())
        {
            return Err(Error::Invalid);
        }
        let next = if page_info.has_next_page {
            let end = page_info.end_cursor.ok_or(Error::Invalid)?;
            if !valid_cursor(&end) || Some(end.as_str()) == cursor {
                return Err(Error::Invalid);
            }
            Some(end)
        } else {
            None
        };
        Ok(Page { items: nodes, next })
    }

    fn present(&self, issue: &Issue) -> Display {
        Display {
            title: format!("{} {}", issue.identifier, issue.title),
            detail: "Assigned to me".into(),
        }
    }

    fn copy_field(&self, issue: &Issue) -> Option<(&'static str, String)> {
        Some(("Copy issue ID", issue.identifier.clone()))
    }

    fn act(&self, _: &Issue) -> Action {
        Action::None
    }
}

#[cfg(test)]
mod tests;
