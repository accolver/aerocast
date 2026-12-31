use crate::*;
use serde::Deserialize;
use std::num::NonZeroU64 as Id;

const ORIGIN: &str = "https://gitlab.com";

struct GitLab;

pub fn connector() -> impl Connector {
    GitLab
}

#[derive(Deserialize)]
struct Project {
    id: Id,
    path_with_namespace: String,
}

#[derive(Deserialize)]
struct MergeRequest {
    project_id: Id,
    iid: Id,
    title: String,
    state: String,
    web_url: String,
}

#[derive(Deserialize)]
struct Pipeline {
    project_id: Id,
    id: Id,
    #[serde(rename = "ref")]
    git_ref: String,
    status: String,
    web_url: String,
}

enum Activity {
    Merge { iid: Id, title: String },
    Failure { id: Id, git_ref: String },
}

struct Record {
    project: String,
    activity: Activity,
    link: String,
}

fn read<T: serde::de::DeserializeOwned>(
    c: &mut dyn Client,
    name: &str,
    params: &[(&str, &str)],
) -> Result<T> {
    c.check()?;
    let data = c.get(name, params)?;
    c.check()?;
    serde_json::from_value(data).map_err(|_| Error::Invalid)
}

impl Project {
    fn validate(&self) -> Result<()> {
        let path = &self.path_with_namespace;
        if !path.contains('/')
            || path.split('/').any(|part| {
                matches!(part, "" | "." | ".." | "-")
                    || !part
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            })
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }

    fn record(&self, activity: Activity, link: String) -> Result<Record> {
        let (route, id) = match &activity {
            Activity::Merge { iid, .. } => ("merge_requests", iid),
            Activity::Failure { id, .. } => ("pipelines", id),
        };
        let project = &self.path_with_namespace;
        if link != format!("{ORIGIN}/{project}/-/{route}/{id}") {
            return Err(Error::Invalid);
        }
        Ok(Record {
            project: project.clone(),
            activity,
            link,
        })
    }
}

impl Connector for GitLab {
    type Record = Record;

    fn definition(&self) -> Definition {
        Definition {
            id: "gitlab.activity",
            version: 1,
            provider: "gitlab",
            title: "GitLab merge requests and failed pipelines",
            permission: "Show open merge requests and failed pipelines in selected projects. GitLab grants read access to the entire API, including all accessible groups, projects and registries.",
            scopes: &["read_api"],
            links: &[ORIGIN],
            operations: &[
                Operation {
                    name: "projects",
                    phase: Phase::Discover,
                    origin: ORIGIN,
                    path: "/api/v4/projects",
                    query: &[
                        "membership=true",
                        "simple=true",
                        "order_by=id",
                        "sort=desc",
                        "per_page=50",
                        "page",
                    ],
                },
                Operation {
                    name: "project",
                    phase: Phase::Fetch,
                    origin: ORIGIN,
                    path: "/api/v4/projects/{resource}",
                    query: &[],
                },
                Operation {
                    name: "merges",
                    phase: Phase::Fetch,
                    origin: ORIGIN,
                    path: "/api/v4/projects/{resource}/merge_requests",
                    query: &[
                        "state=opened",
                        "order_by=updated_at",
                        "sort=desc",
                        "per_page",
                    ],
                },
                Operation {
                    name: "failures",
                    phase: Phase::Fetch,
                    origin: ORIGIN,
                    path: "/api/v4/projects/{resource}/pipelines",
                    query: &["status=failed", "order_by=id", "sort=desc", "per_page"],
                },
            ],
        }
    }

    fn discover(&self, c: &mut dyn Client, cursor: Option<&str>) -> Result<Page<Resource>> {
        let page = cursor.unwrap_or("1");
        let n = page.parse::<u8>().map_err(|_| Error::Invalid)?;
        if !(1..=10).contains(&n) || page != n.to_string() {
            return Err(Error::Invalid);
        }
        let projects: Vec<Project> = read(c, "projects", &[("page", page)])?;
        if projects.len() > 50 {
            return Err(Error::Invalid);
        }
        let next = (projects.len() == 50 && n < 10).then(|| (n + 1).to_string());
        let mut items = Vec::new();
        for project in projects {
            project.validate()?;
            items.push(Resource {
                id: project.id.to_string(),
                label: project.path_with_namespace,
            });
        }
        Ok(Page { items, next })
    }

    fn fetch(
        &self,
        c: &mut dyn Client,
        resource: &str,
        bounds: Bounds,
        cursor: Option<&str>,
    ) -> Result<Page<Record>> {
        let id = resource.parse::<Id>().map_err(|_| Error::Invalid)?;
        if resource != id.to_string() || cursor.is_some() {
            return Err(Error::Invalid);
        }
        let mut items = Vec::new();
        let limit = bounds.remaining.min(50);
        if limit == 0 {
            return Ok(Page { items, next: None });
        }
        // Re-resolve the selected numeric ID after project moves or renames.
        let project: Project = read(c, "project", &[])?;
        if project.id != id {
            return Err(Error::Invalid);
        }
        project.validate()?;
        let count = limit.div_ceil(2);
        let merges: Vec<MergeRequest> = read(c, "merges", &[("per_page", &count.to_string())])?;
        for mr in merges.into_iter().take(count) {
            if mr.project_id != id || mr.state != "opened" || mr.title.trim().is_empty() {
                return Err(Error::Invalid);
            }
            items.push(project.record(
                Activity::Merge {
                    iid: mr.iid,
                    title: mr.title,
                },
                mr.web_url,
            )?);
        }
        let count = (limit - items.len()).min(25);
        if count > 0 {
            let failures: Vec<Pipeline> = read(c, "failures", &[("per_page", &count.to_string())])?;
            for run in failures.into_iter().take(count) {
                if run.project_id != id || run.status != "failed" || run.git_ref.trim().is_empty() {
                    return Err(Error::Invalid);
                }
                items.push(project.record(
                    Activity::Failure {
                        id: run.id,
                        git_ref: run.git_ref,
                    },
                    run.web_url,
                )?);
            }
        }
        Ok(Page { items, next: None })
    }

    fn present(&self, record: &Record) -> Display {
        let project = &record.project;
        match &record.activity {
            Activity::Merge { iid, title } => Display {
                title: title.clone(),
                detail: format!("{project} · Open merge request !{iid}"),
            },
            Activity::Failure { id, git_ref } => Display {
                title: format!("Failed pipeline #{id}"),
                detail: format!("{project} · {git_ref}"),
            },
        }
    }

    fn copy_field(&self, record: &Record) -> Option<(&'static str, String)> {
        Some(("Copy project", record.project.clone()))
    }

    fn act(&self, record: &Record) -> Action {
        Action::Open(record.link.clone())
    }
}

#[cfg(test)]
mod tests;
