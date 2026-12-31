use crate::*;
use serde::Deserialize;

const ORIGIN: &str = "https://sentry.io";

struct Sentry {
    organization: Option<&'static str>,
}

pub fn connector() -> impl Connector {
    Sentry {
        organization: option_env!("AEROCAST_SENTRY_ORG"),
    }
}

impl Sentry {
    fn slug(&self) -> Result<&'static str> {
        let slug = self.organization.ok_or(Error::Unsupported)?;
        if slug.is_empty()
            || slug.len() > 63
            || slug.starts_with('-')
            || slug.ends_with('-')
            || !slug.bytes().any(|b| b.is_ascii_lowercase())
            || !slug
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(Error::Invalid);
        }
        Ok(slug)
    }
}

#[derive(Deserialize)]
struct Project {
    id: String,
    slug: String,
}

#[derive(Deserialize)]
struct Choice {
    #[serde(flatten)]
    project: Project,
    #[serde(rename = "hasAccess")]
    accessible: bool,
}

#[derive(Deserialize)]
struct Issue {
    id: String,
    project: Project,
    status: String,
    title: String,
}

// In particular, reject Sentry's all-projects selector (-1).
fn check_id(id: &str) -> Result<()> {
    if id.starts_with('0')
        || id.len() > 20
        || !id.bytes().all(|b| b.is_ascii_digit())
        || id.is_empty()
    {
        return Err(Error::Invalid);
    }
    Ok(())
}

fn read<'a, T: serde::de::DeserializeOwned>(
    c: &mut dyn Client,
    operation: &str,
    mut args: Vec<(&str, &'a str)>,
    cursor: Option<&'a str>,
) -> Result<Vec<T>> {
    c.check()?;
    if let Some(value) = cursor {
        if value.is_empty() || value.contains("://") || value.chars().any(char::is_control) {
            return Err(Error::Invalid);
        }
        args.push(("cursor", value));
    }
    let data = c.get(operation, &args)?;
    c.check()?;
    serde_json::from_value(data).map_err(|_| Error::Invalid)
}

impl Connector for Sentry {
    type Record = Issue;

    fn definition(&self) -> Definition {
        Definition {
            id: "sentry.issues",
            version: 1,
            provider: "sentry",
            title: "Sentry Issues",
            permission: "Read organization data, issues and events across accessible projects. AeroCast shows unresolved issues only in selected projects.",
            scopes: &["org:read", "event:read"],
            links: &[ORIGIN],
            operations: &[
                Operation {
                    name: "projects",
                    phase: Phase::Discover,
                    origin: ORIGIN,
                    path: "/api/0/organizations/{organization}/projects/",
                    query: &["per_page=100", "cursor"],
                },
                Operation {
                    name: "issues",
                    phase: Phase::Fetch,
                    origin: ORIGIN,
                    path: "/api/0/organizations/{organization}/issues/",
                    query: &[
                        "project={resource}",
                        "query=is:unresolved",
                        "sort=date",
                        "limit",
                        "cursor",
                    ],
                },
            ],
        }
    }

    fn discover(&self, c: &mut dyn Client, cursor: Option<&str>) -> Result<Page<Resource>> {
        let org = self.slug()?;
        let choices = read::<Choice>(c, "projects", vec![("organization", org)], cursor)?;
        let mut items = Vec::new();
        for choice in choices.into_iter().take(100).filter(|p| p.accessible) {
            let Project { id, slug } = choice.project;
            check_id(&id)?;
            if slug.trim().is_empty() || slug.chars().any(char::is_control) {
                return Err(Error::Invalid);
            }
            items.push(Resource {
                id,
                label: format!("{org}/{slug}"),
            });
        }
        // Sentry's next cursor is in Link, which Client::get does not expose.
        Ok(Page { items, next: None })
    }

    fn fetch(
        &self,
        c: &mut dyn Client,
        resource: &str,
        bounds: Bounds,
        cursor: Option<&str>,
    ) -> Result<Page<Issue>> {
        check_id(resource)?;
        let org = self.slug()?;
        let count = bounds.remaining.min(50);
        let mut items = Vec::new();
        if count == 0 {
            return Ok(Page { items, next: None });
        }
        let limit = count.to_string();
        let issues = read::<Issue>(
            c,
            "issues",
            vec![("organization", org), ("limit", &limit)],
            cursor,
        )?;
        for issue in issues.into_iter().take(count) {
            if issue.project.id != resource {
                return Err(Error::Denied);
            }
            check_id(&issue.id)?;
            if issue.status != "unresolved"
                || issue.title.trim().is_empty()
                || issue.project.slug.trim().is_empty()
                || issue.project.slug.chars().any(char::is_control)
            {
                return Err(Error::Invalid);
            }
            items.push(issue);
        }
        Ok(Page { items, next: None })
    }

    fn present(&self, r: &Issue) -> Display {
        Display {
            title: r.title.clone(),
            detail: format!("{} · Unresolved", r.project.slug),
        }
    }

    fn copy_field(&self, issue: &Issue) -> Option<(&'static str, String)> {
        Some(("Copy project", issue.project.slug.clone()))
    }

    fn act(&self, r: &Issue) -> Action {
        // Never use provider-supplied permalinks or organization hosts.
        let Ok(org) = self.slug() else {
            return Action::None;
        };
        Action::Open(format!("{ORIGIN}/organizations/{org}/issues/{}/", r.id))
    }
}

#[cfg(test)]
mod tests;
