use crate::*;
use serde_json::Value;

const API: &str = "https://dev.azure.com";
const PROVIDER: &str = "azure_devops";
const ASSIGNED: &str = "SELECT [System.Id] FROM WorkItems WHERE [System.TeamProject] = @project AND [System.AssignedTo] = @Me ORDER BY [System.ChangedDate] DESC";

#[derive(Clone, Copy)]
struct Project {
    org: &'static str,
    id: &'static str,
}

fn project() -> Project {
    Project {
        org: option_env!("AEROCAST_AZURE_DEVOPS_ORG").unwrap_or(""),
        id: option_env!("AEROCAST_AZURE_DEVOPS_PROJECT").unwrap_or(""),
    }
}

struct Assigned {
    project: Project,
    query: &'static str,
}

pub fn connector() -> impl Connector {
    Assigned {
        project: project(),
        query: option_env!("AEROCAST_AZURE_DEVOPS_QUERY").unwrap_or(""),
    }
}

struct Reviews(Project);

// Contract v1 auto-discovers only connector(). Code access needs its own grant.
#[allow(dead_code, reason = "second entry point for explicit registry wiring")]
pub fn reviews() -> impl Connector {
    Reviews(project())
}

fn guid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
        && s != "00000000-0000-0000-0000-000000000000"
}

impl Project {
    fn check(self) -> Result<()> {
        if !guid(self.id)
            || self.org.len() > 50
            || !self.org.starts_with(|c: char| c.is_ascii_alphanumeric())
            || self.org.ends_with('-')
            || !self
                .org
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(Error::Unsupported);
        }
        Ok(())
    }

    fn web(self) -> String {
        format!("{API}/{}/{}", self.org, self.id)
    }
}

fn text(v: &Value) -> Result<&str> {
    v.as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or(Error::Invalid)
}

fn number(v: &Value) -> Result<u64> {
    v.as_u64()
        .filter(|n| (1..=i32::MAX as u64).contains(n))
        .ok_or(Error::Invalid)
}

struct Item {
    title: String,
    detail: String,
    link: String,
}

impl Assigned {
    fn verify(&self, c: &mut dyn Client, discovery: bool) -> Result<()> {
        self.project.check()?;
        if !guid(self.query) {
            return Err(Error::Unsupported);
        }
        c.check()?;
        let mut params = vec![("org", self.project.org), ("query", self.query)];
        let op = if discovery {
            params.push(("project", self.project.id));
            "assignment_source"
        } else {
            "verify_assignment"
        };
        let data = c.get(op, &params)?;
        // Only run the reviewed flat query, never arbitrary saved WIQL.
        if !text(&data["id"])?.eq_ignore_ascii_case(self.query)
            || !text(&data["wiql"])?
                .split_whitespace()
                .map(str::to_ascii_lowercase)
                .eq(ASSIGNED.split_whitespace().map(str::to_ascii_lowercase))
        {
            return Err(Error::Denied);
        }
        Ok(())
    }
}

impl Connector for Assigned {
    type Record = Item;

    fn definition(&self) -> Definition {
        Definition {
            id: "azure_devops.assigned",
            version: 1,
            provider: PROVIDER,
            title: "Azure DevOps · Assigned to me",
            permission: "Read work items, queries, boards and tracking metadata across accessible projects. Show only assignments in the selected project.",
            scopes: &["vso.work"],
            links: &[API],
            operations: &[
                Operation {
                    name: "assignment_source",
                    phase: Phase::Discover,
                    origin: API,
                    path: "/{org}/{project}/_apis/wit/queries/{query}",
                    query: &["api-version=7.1", "$expand=wiql"],
                },
                Operation {
                    name: "verify_assignment",
                    phase: Phase::Fetch,
                    origin: API,
                    path: "/{org}/{resource}/_apis/wit/queries/{query}",
                    query: &["api-version=7.1", "$expand=wiql"],
                },
                Operation {
                    name: "assigned",
                    phase: Phase::Fetch,
                    origin: API,
                    path: "/{org}/{resource}/_apis/wit/wiql/{query}",
                    query: &["api-version=7.1", "$top"],
                },
                Operation {
                    name: "summaries",
                    phase: Phase::Fetch,
                    origin: API,
                    path: "/{org}/{resource}/_apis/wit/workitems",
                    query: &[
                        "api-version=7.1",
                        "fields=System.Title,System.State",
                        "ids",
                        "asOf",
                    ],
                },
            ],
        }
    }

    fn discover(&self, c: &mut dyn Client, cursor: Option<&str>) -> Result<Page<Resource>> {
        if cursor.is_some() {
            return Err(Error::Invalid);
        }
        self.verify(c, true)?;
        Ok(Page {
            items: vec![Resource {
                id: self.project.id.into(),
                label: format!(
                    "{} / {} · My assignments",
                    self.project.org, self.project.id
                ),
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
    ) -> Result<Page<Item>> {
        if resource != self.project.id || cursor.is_some() {
            return Err(Error::Denied);
        }
        let limit = bounds.remaining.min(50);
        if limit == 0 {
            return Ok(Page {
                items: vec![],
                next: None,
            });
        }
        self.verify(c, false)?;
        c.check()?;
        let result = c.get(
            "assigned",
            &[
                ("org", self.project.org),
                ("query", self.query),
                ("$top", &limit.to_string()),
            ],
        )?;
        if result["queryType"] != "flat" {
            return Err(Error::Invalid);
        }
        let mut ids = Vec::new();
        for row in result["workItems"]
            .as_array()
            .ok_or(Error::Invalid)?
            .iter()
            .take(limit)
        {
            let id = number(&row["id"])?;
            if ids.contains(&id) {
                return Err(Error::Invalid);
            }
            ids.push(id);
        }
        if ids.is_empty() {
            return Ok(Page {
                items: vec![],
                next: None,
            });
        }
        let list = ids.iter().map(u64::to_string).collect::<Vec<_>>().join(",");
        c.check()?;
        let data = c.get(
            "summaries",
            &[
                ("org", self.project.org),
                ("ids", &list),
                ("asOf", text(&result["asOf"])?),
            ],
        )?;
        let mut rows = std::collections::BTreeMap::new();
        for row in data["value"].as_array().ok_or(Error::Invalid)? {
            let id = number(&row["id"])?;
            if !ids.contains(&id) || rows.insert(id, &row["fields"]).is_some() {
                return Err(Error::Invalid);
            }
        }
        let mut items = Vec::new();
        for id in ids {
            let fields = rows.get(&id).ok_or(Error::Invalid)?;
            items.push(Item {
                title: text(&fields["System.Title"])?.into(),
                detail: format!("#{id} · {}", text(&fields["System.State"])?),
                link: format!("{}/_workitems/edit/{id}", self.project.web()),
            });
        }
        Ok(Page { items, next: None })
    }

    fn present(&self, r: &Item) -> Display {
        Display {
            title: r.title.clone(),
            detail: r.detail.clone(),
        }
    }

    fn act(&self, r: &Item) -> Action {
        Action::Open(r.link.clone())
    }
}

impl Connector for Reviews {
    type Record = Item;

    fn definition(&self) -> Definition {
        Definition {
            id: "azure_devops.reviews",
            version: 1,
            provider: PROVIDER,
            title: "Azure DevOps · Review requests",
            permission: "Read profile and organization metadata, source code and version history across accessible repositories. Show only direct pending reviews in the configured project.",
            scopes: &["vso.profile", "vso.code"],
            links: &[API],
            operations: &[
                Operation {
                    name: "reviewer",
                    phase: Phase::Discover,
                    origin: "https://app.vssps.visualstudio.com",
                    path: "/_apis/profile/profiles/me",
                    query: &["api-version=7.1"],
                },
                Operation {
                    name: "requests",
                    phase: Phase::Fetch,
                    origin: API,
                    path: "/{org}/{project}/_apis/git/pullrequests",
                    query: &[
                        "api-version=7.1",
                        "searchCriteria.status=active",
                        "searchCriteria.reviewerId={resource}",
                        "$top",
                        "$skip",
                    ],
                },
            ],
        }
    }

    fn discover(&self, c: &mut dyn Client, cursor: Option<&str>) -> Result<Page<Resource>> {
        self.0.check()?;
        if cursor.is_some() {
            return Err(Error::Invalid);
        }
        c.check()?;
        let profile = c.get("reviewer", &[])?;
        let id = text(&profile["id"])?;
        if !guid(id) {
            return Err(Error::Invalid);
        }
        Ok(Page {
            items: vec![Resource {
                id: id.into(),
                label: format!("{} / {} · My reviews", self.0.org, self.0.id),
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
    ) -> Result<Page<Item>> {
        self.0.check()?;
        if !guid(resource) {
            return Err(Error::Denied);
        }
        let skip = cursor
            .unwrap_or("0")
            .parse::<usize>()
            .map_err(|_| Error::Invalid)?;
        if skip >= 500 || cursor.is_some_and(|s| s != skip.to_string() || skip == 0) {
            return Err(Error::Invalid);
        }
        let limit = bounds.remaining.min(50);
        let mut items = Vec::new();
        if limit == 0 {
            return Ok(Page { items, next: None });
        }
        c.check()?;
        let data = c.get(
            "requests",
            &[
                ("org", self.0.org),
                ("project", self.0.id),
                ("$top", &limit.to_string()),
                ("$skip", &skip.to_string()),
            ],
        )?;
        let rows = data["value"].as_array().ok_or(Error::Invalid)?;
        for row in rows.iter().take(limit) {
            let repo = &row["repository"];
            let repo_id = text(&repo["id"])?;
            if !guid(repo_id) || !text(&repo["project"]["id"])?.eq_ignore_ascii_case(self.0.id) {
                return Err(Error::Denied);
            }
            let reviewers = row["reviewers"].as_array().ok_or(Error::Invalid)?;
            if row["status"] != "active"
                || row["isDraft"] == true
                || !reviewers.iter().any(|r| {
                    r["id"]
                        .as_str()
                        .is_some_and(|id| id.eq_ignore_ascii_case(resource))
                        && r["vote"] == 0
                        && r["hasDeclined"] != true
                })
            {
                continue;
            }
            let id = number(&row["pullRequestId"])?;
            items.push(Item {
                title: text(&row["title"])?.into(),
                detail: format!("{} · PR #{id}", text(&repo["name"])?),
                link: format!("{}/_git/{repo_id}/pullrequest/{id}", self.0.web()),
            });
        }
        let next = (rows.len() >= limit && skip + limit < 500).then(|| (skip + limit).to_string());
        Ok(Page { items, next })
    }

    fn present(&self, r: &Item) -> Display {
        Display {
            title: r.title.clone(),
            detail: r.detail.clone(),
        }
    }

    fn act(&self, r: &Item) -> Action {
        Action::Open(r.link.clone())
    }
}

#[cfg(test)]
mod tests;
