use crate::*;
use jiff::Timestamp;
use serde::Deserialize;
use std::collections::BTreeMap;

struct CircleCi;

pub fn connector() -> impl Connector {
    CircleCi
}

#[derive(Deserialize)]
struct Collection<T> {
    data: Vec<T>,
    page: Pagination,
}

#[derive(Deserialize)]
struct Pagination {
    next: Option<String>,
}

fn collection<T: serde::de::DeserializeOwned>(
    c: &mut dyn Client,
    operation: &str,
    cursor: Option<&str>,
) -> Result<Collection<T>> {
    c.check()?;
    let value = match cursor {
        Some(token) => c.get(operation, &[("page[cursor]", token)])?,
        None => c.get(operation, &[])?,
    };
    let result: Collection<T> = serde_json::from_value(value).map_err(|_| Error::Invalid)?;
    if let Some(next) = result.page.next.as_deref()
        && (next.is_empty()
            || next.len() > 8192
            || next.contains("://")
            || next.chars().any(char::is_control)
            || Some(next) == cursor)
    {
        return Err(Error::Invalid);
    }
    Ok(result)
}

fn uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

fn label(s: &str) -> Result<&str> {
    if s.trim().is_empty() || s.chars().any(char::is_control) {
        return Err(Error::Invalid);
    }
    Ok(s)
}

#[derive(Deserialize)]
struct Project {
    id: String,
    attributes: ProjectInfo,
    references: OrganizationRef,
}

#[derive(Deserialize)]
struct ProjectInfo {
    name: String,
    is_followed: bool,
}

#[derive(Deserialize)]
struct OrganizationRef {
    org: Organization,
}

#[derive(Deserialize)]
struct Organization {
    attributes: OrganizationInfo,
}

#[derive(Deserialize)]
struct OrganizationInfo {
    name: String,
}

#[derive(Deserialize)]
struct Run {
    attributes: RunInfo,
    references: RunRefs,
}

#[derive(Deserialize)]
struct RunRefs {
    project: ProjectRef,
    event: Event,
}

#[derive(Deserialize)]
struct ProjectRef {
    id: String,
}

#[derive(Deserialize)]
struct Event {
    attributes: EventInfo,
}

#[derive(Deserialize)]
struct EventInfo {
    vcs: Option<Vcs>,
}

#[derive(Deserialize)]
struct Vcs {
    branch: Option<String>,
}

#[derive(Deserialize)]
struct RunInfo {
    number: u64,
    workflows: Option<Workflows>,
}

#[derive(Deserialize)]
struct Workflows {
    items: Vec<Workflow>,
    is_truncated: bool,
}

#[derive(Deserialize)]
struct Workflow {
    name: Option<String>,
    outcome: Option<String>,
    ended_at: Option<String>,
}

struct Failure {
    branch: String,
    workflow: String,
    run: u64,
    ended: Timestamp,
}

impl Connector for CircleCi {
    type Record = Failure;

    fn definition(&self) -> Definition {
        Definition {
            id: "circleci.failures",
            version: 1,
            provider: "circleci",
            title: "CircleCI · Recent failed workflows by branch",
            permission: "Choose Read: this grants access to all CircleCI resources you can read in authorized organizations. List followed projects and inspect recent runs in selected projects.",
            // Local grant requirement, not a wire OAuth scope. See README.
            scopes: &["Read"],
            links: &[],
            operations: &[
                Operation {
                    name: "projects",
                    phase: Phase::Discover,
                    origin: "https://circleci.com",
                    path: "/api/v3/projects",
                    query: &["filter[following]=true", "page[limit]=50", "page[cursor]"],
                },
                Operation {
                    name: "runs",
                    phase: Phase::Fetch,
                    origin: "https://circleci.com",
                    path: "/api/v3/runs",
                    query: &[
                        "filter[project_id]={resource}",
                        "page[limit]=20",
                        "page[cursor]",
                    ],
                },
            ],
        }
    }

    fn discover(&self, c: &mut dyn Client, cursor: Option<&str>) -> Result<Page<Resource>> {
        let projects = collection::<Project>(c, "projects", cursor)?;
        let mut items = Vec::new();
        for p in projects.data {
            if !uuid(&p.id) || !p.attributes.is_followed {
                return Err(Error::Invalid);
            }
            let org = label(&p.references.org.attributes.name)?;
            let name = label(&p.attributes.name)?;
            items.push(Resource {
                id: p.id,
                label: format!("{org} / {name}"),
            });
        }
        Ok(Page {
            items,
            next: projects.page.next,
        })
    }

    fn fetch(
        &self,
        c: &mut dyn Client,
        resource: &str,
        bounds: Bounds,
        cursor: Option<&str>,
    ) -> Result<Page<Failure>> {
        if !uuid(resource) || cursor.is_some() {
            return Err(Error::Invalid);
        }
        let mut latest = BTreeMap::<String, Failure>::new();
        let mut next = None;
        // Aggregate before emitting rows: a rerun on an older pipeline can
        // finish later than every workflow on the first page.
        for _ in 0..2 {
            if bounds.remaining == 0 {
                break;
            }
            let runs = collection::<Run>(c, "runs", next.as_deref())?;
            if runs.data.len() > 20 {
                return Err(Error::Invalid);
            }
            for run in runs.data {
                c.check()?;
                if run.references.project.id != resource {
                    return Err(Error::Denied);
                }
                let Some(branch) = run.references.event.attributes.vcs.and_then(|v| v.branch)
                else {
                    continue;
                };
                let Some(workflows) = run.attributes.workflows else {
                    continue;
                };
                if workflows.is_truncated {
                    return Err(Error::Limited);
                }
                for w in workflows.items {
                    if w.outcome.as_deref() != Some("failed") {
                        continue;
                    }
                    let ended: Timestamp = w
                        .ended_at
                        .as_deref()
                        .ok_or(Error::Invalid)?
                        .parse()
                        .map_err(|_| Error::Invalid)?;
                    if latest.get(&branch).is_some_and(|old| old.ended >= ended) {
                        continue;
                    }
                    let failure = Failure {
                        branch: label(&branch)?.to_owned(),
                        workflow: label(w.name.as_deref().ok_or(Error::Invalid)?)?.to_owned(),
                        run: run.attributes.number,
                        ended,
                    };
                    latest.insert(branch.clone(), failure);
                }
            }
            next = runs.page.next;
            if next.is_none() {
                break;
            }
        }
        let mut items: Vec<_> = latest.into_values().collect();
        items.sort_by_key(|f| std::cmp::Reverse(f.ended));
        items.truncate(bounds.remaining.min(50));
        Ok(Page { items, next: None })
    }

    fn present(&self, r: &Failure) -> Display {
        Display {
            title: format!("{} · {}", r.branch, r.workflow),
            detail: format!("Run #{} · Failed at {}", r.run, r.ended),
        }
    }

    fn copy_field(&self, record: &Failure) -> Option<(&'static str, String)> {
        Some(("Copy branch", record.branch.clone()))
    }

    fn act(&self, _: &Failure) -> Action {
        Action::None
    }
}

#[cfg(test)]
mod tests;
