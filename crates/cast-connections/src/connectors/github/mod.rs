use crate::*;

// These are also the complete allowlist for the broker's q={resource}.
const REVIEWS: &str = "is:public is:open is:pr review-requested:@me";
const ASSIGNED: &str = "is:public is:open is:issue assignee:@me";
const PAGE_SIZE: usize = 10;

struct GitHub;

pub fn connector() -> impl Connector {
    GitHub
}

struct WorkItem {
    title: String,
    repository: String,
    number: u64,
    review: bool,
    link: String,
}

impl Connector for GitHub {
    type Record = WorkItem;

    fn definition(&self) -> Definition {
        Definition {
            id: "github.work",
            version: 1,
            provider: "github",
            title: "GitHub reviews and issues",
            permission: "Read public GitHub data, including profiles and repository contents. Search selected public queues; responses include bodies, but only titles and references are shown.",
            scopes: &[],
            links: &["https://github.com"],
            operations: &[Operation {
                name: "work",
                phase: Phase::Fetch,
                origin: "https://api.github.com",
                path: "/search/issues",
                query: &[
                    "q={resource}",
                    "sort=updated",
                    "order=desc",
                    "per_page=10",
                    "page",
                ],
            }],
        }
    }

    fn discover(&self, c: &mut dyn Client, cursor: Option<&str>) -> Result<Page<Resource>> {
        c.check()?;
        if cursor.is_some() {
            return Err(Error::Invalid);
        }
        Ok(Page {
            items: vec![
                Resource {
                    id: REVIEWS.into(),
                    label: "Public pull requests awaiting my review".into(),
                },
                Resource {
                    id: ASSIGNED.into(),
                    label: "Open public issues assigned to me".into(),
                },
            ],
            next: None,
        })
    }

    fn fetch(
        &self,
        c: &mut dyn Client,
        resource: &str,
        bounds: Bounds,
        cursor: Option<&str>,
    ) -> Result<Page<WorkItem>> {
        c.check()?;
        let review = match resource {
            REVIEWS => true,
            ASSIGNED => false,
            _ => return Err(Error::Denied),
        };
        let page = match cursor {
            None => 1,
            Some("2") => 2,
            Some("3") => 3,
            Some("4") => 4,
            Some("5") => 5,
            _ => return Err(Error::Invalid),
        };
        if bounds.remaining == 0 {
            return Ok(Page {
                items: vec![],
                next: None,
            });
        }
        let data = c.get("work", &[("page", &page.to_string())])?;
        c.check()?;
        if data["incomplete_results"].as_bool().ok_or(Error::Invalid)? {
            return Err(Error::Limited);
        }
        let total = data["total_count"].as_u64().ok_or(Error::Invalid)?;
        let rows = data["items"].as_array().ok_or(Error::Invalid)?;
        if rows.len() > PAGE_SIZE || rows.len() as u64 > total {
            return Err(Error::Invalid);
        }
        let items = rows
            .iter()
            .take(bounds.remaining)
            .map(|row| work_item(row, review))
            .collect::<Result<Vec<_>>>()?;
        let more = rows.len() == PAGE_SIZE
            && bounds.remaining > PAGE_SIZE
            && page < 5
            && total > (page * PAGE_SIZE) as u64;
        Ok(Page {
            items,
            next: more.then(|| (page + 1).to_string()),
        })
    }

    fn present(&self, item: &WorkItem) -> Display {
        let queue = if item.review {
            "Review requested"
        } else {
            "Assigned to me"
        };
        Display {
            title: item.title.clone(),
            detail: format!("{} #{} · {queue}", item.repository, item.number),
        }
    }

    fn copy_field(&self, item: &WorkItem) -> Option<(&'static str, String)> {
        Some((
            "Copy reference",
            format!("{}#{}", item.repository, item.number),
        ))
    }

    fn act(&self, item: &WorkItem) -> Action {
        Action::Open(item.link.clone())
    }
}

fn work_item(row: &serde_json::Value, review: bool) -> Result<WorkItem> {
    let title = row["title"].as_str().ok_or(Error::Invalid)?;
    let number = row["number"].as_u64().ok_or(Error::Invalid)?;
    if title.trim().is_empty() || number == 0 || row["state"] != "open" {
        return Err(Error::Invalid);
    }
    match row.get("pull_request") {
        Some(pr) if review && pr.is_object() => {}
        None if !review => {}
        _ => return Err(Error::Invalid),
    }

    // Compare exact strings before any URL parser can normalize hostile segments.
    let repository = row["repository_url"]
        .as_str()
        .and_then(|s| s.strip_prefix("https://api.github.com/repos/"))
        .ok_or(Error::Invalid)?;
    let (owner, repo) = repository.split_once('/').ok_or(Error::Invalid)?;
    if owner.is_empty()
        || !owner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        || matches!(
            owner.to_ascii_lowercase().as_str(),
            "login" | "logout" | "redirect"
        )
        || matches!(repo, "" | "." | "..")
        || !repo
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
    {
        return Err(Error::Invalid);
    }
    let path = if review { "pull" } else { "issues" };
    let link = format!("https://github.com/{repository}/{path}/{number}");
    if row["html_url"].as_str() != Some(link.as_str()) {
        return Err(Error::Invalid);
    }
    Ok(WorkItem {
        title: title.into(),
        repository: repository.into(),
        number,
        review,
        link,
    })
}

#[cfg(test)]
mod tests;
