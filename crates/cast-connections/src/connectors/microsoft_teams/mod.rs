//! Tenant-bound navigation for directly joined Microsoft Teams.
use crate::*;
use serde::{Deserialize, de::DeserializeOwned};

const GRAPH: &str = "https://graph.microsoft.com";
const TEAMS: &str = "https://teams.microsoft.com";
const JOINED: Operation = Operation {
    name: "joined_teams",
    phase: Phase::Discover,
    origin: GRAPH,
    path: "/v1.0/me/joinedTeams",
    query: &["$skiptoken"],
};
const TEAM: Operation = Operation {
    name: "team",
    phase: Phase::Fetch,
    origin: GRAPH,
    path: "/v1.0/teams/{resource}",
    query: &["$select=id,displayName,tenantId"],
};
const PRIMARY: Operation = Operation {
    name: "primary_channel",
    phase: Phase::Fetch,
    origin: GRAPH,
    path: "/v1.0/teams/{resource}/primaryChannel",
    query: &["$select=id"],
};
const CHANNELS: Operation = Operation {
    name: "channels",
    phase: Phase::Fetch,
    origin: GRAPH,
    path: "/v1.0/teams/{resource}/channels",
    query: &[
        "$select=id,displayName,tenantId,membershipType",
        "$skiptoken",
    ],
};

struct Teams {
    tenant: &'static str,
}

pub fn connector() -> impl Connector {
    Teams {
        tenant: option_env!("AEROCAST_MICROSOFT_TENANT").unwrap_or(""),
    }
}

#[derive(Deserialize)]
struct Collection<T> {
    value: Vec<T>,
    #[serde(rename = "@odata.nextLink")]
    next: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Team {
    id: String,
    display_name: String,
    tenant_id: String,
}

#[derive(Deserialize)]
struct Primary {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Channel {
    id: String,
    display_name: String,
    tenant_id: String,
    membership_type: String,
}

struct Destination {
    name: String,
    detail: String,
    link: String,
}

fn guid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

fn valid_name(s: &str) -> bool {
    !s.trim().is_empty() && !s.chars().any(char::is_control)
}

fn channel_segment(id: &str) -> Result<String> {
    let (key, domain) = id
        .strip_prefix("19:")
        .and_then(|s| s.split_once('@'))
        .ok_or(Error::Invalid)?;
    if !matches!(domain, "thread.tacv2" | "thread.skype")
        || key.is_empty()
        || !key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    {
        return Err(Error::Invalid);
    }
    Ok(format!("19%3A{key}%40{domain}"))
}

fn read<T: DeserializeOwned>(c: &mut dyn Client, op: Operation, cursor: Option<&str>) -> Result<T> {
    c.check()?;
    let params = cursor.map(|token| ("$skiptoken", token));
    let data = c.get(op.name, params.as_slice())?;
    c.check()?;
    serde_json::from_value(data).map_err(|_| Error::Invalid)
}

// Accept only a continuation of this exact collection and field projection.
fn continuation(link: &str, op: Operation, resource: &str) -> Result<String> {
    let (base, query) = link.split_once('?').ok_or(Error::Invalid)?;
    if base != format!("{GRAPH}{}", op.path.replace("{resource}", resource))
        || link.contains('#')
        || link.chars().any(char::is_control)
    {
        return Err(Error::Invalid);
    }
    let mut select = op.query.iter().find_map(|q| q.strip_prefix("$select="));
    let mut token = None;
    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        match key.as_ref() {
            "$select" if select == Some(value.as_ref()) => select = None,
            "$skiptoken"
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
    if select.is_some() {
        return Err(Error::Invalid);
    }
    token.ok_or(Error::Invalid)
}

impl Connector for Teams {
    type Record = Destination;

    fn definition(&self) -> Definition {
        Definition {
            id: "microsoft.teams",
            version: 1,
            provider: "microsoft",
            title: "Microsoft Teams",
            permission: "Read names and descriptions of accessible teams and channels, including those outside your selection. Show names only for selected teams and their channels. No messages.",
            scopes: &["Team.ReadBasic.All", "Channel.ReadBasic.All"],
            operations: &[JOINED, TEAM, PRIMARY, CHANNELS],
            links: &[TEAMS],
        }
    }

    fn discover(&self, c: &mut dyn Client, cursor: Option<&str>) -> Result<Page<Resource>> {
        if !guid(self.tenant) {
            return Err(Error::Unsupported);
        }
        let page: Collection<Team> = read(c, JOINED, cursor)?;
        let mut items = Vec::new();
        for team in page.value {
            if !guid(&team.id) || !guid(&team.tenant_id) || !valid_name(&team.display_name) {
                return Err(Error::Invalid);
            }
            if team.tenant_id.eq_ignore_ascii_case(self.tenant) {
                items.push(Resource {
                    id: team.id,
                    label: team.display_name,
                });
            }
        }
        let next = page
            .next
            .as_deref()
            .map(|s| continuation(s, JOINED, ""))
            .transpose()?;
        Ok(Page { items, next })
    }

    fn fetch(
        &self,
        c: &mut dyn Client,
        resource: &str,
        bounds: Bounds,
        cursor: Option<&str>,
    ) -> Result<Page<Destination>> {
        if !guid(self.tenant) || !guid(resource) {
            return Err(Error::Invalid);
        }
        let mut items = Vec::new();
        if bounds.remaining == 0 {
            return Ok(Page { items, next: None });
        }
        let team: Team = read(c, TEAM, None)?;
        if !team.id.eq_ignore_ascii_case(resource)
            || !team.tenant_id.eq_ignore_ascii_case(self.tenant)
        {
            return Err(Error::Denied);
        }
        if !valid_name(&team.display_name) {
            return Err(Error::Invalid);
        }
        let target = format!("groupId={resource}&tenantId={}", self.tenant);
        if cursor.is_none() {
            let primary: Primary = read(c, PRIMARY, None)?;
            let id = channel_segment(&primary.id)?;
            items.push(Destination {
                name: team.display_name.clone(),
                detail: "Team".into(),
                link: format!("{TEAMS}/l/team/{id}/conversations?{target}"),
            });
            if items.len() == bounds.remaining {
                return Ok(Page { items, next: None });
            }
        }
        let page: Collection<Channel> = read(c, CHANNELS, cursor)?;
        for channel in page.value {
            if items.len() == bounds.remaining {
                break;
            }
            if !channel.tenant_id.eq_ignore_ascii_case(self.tenant) {
                continue;
            }
            let flag = match channel.membership_type.as_str() {
                "standard" => "",
                "private" => "&ngc=true",
                _ => continue, // Shared links explicitly allow cross-tenant navigation.
            };
            let id = channel_segment(&channel.id)?;
            let name = channel.display_name;
            if !valid_name(&name)
                || matches!(name.as_str(), "." | "..")
                || name.contains(['/', '\\', '%'])
            {
                return Err(Error::Invalid);
            }
            let segment = url::form_urlencoded::byte_serialize(name.as_bytes())
                .collect::<String>()
                .replace('+', "%20");
            items.push(Destination {
                name,
                detail: team.display_name.clone(),
                link: format!("{TEAMS}/l/channel/{id}/{segment}?{target}{flag}"),
            });
        }
        let next = page
            .next
            .as_deref()
            .map(|s| continuation(s, CHANNELS, resource))
            .transpose()?;
        Ok(Page { items, next })
    }

    fn present(&self, record: &Destination) -> Display {
        Display {
            title: record.name.clone(),
            detail: record.detail.clone(),
        }
    }

    fn act(&self, record: &Destination) -> Action {
        Action::Open(record.link.clone())
    }
}

#[cfg(test)]
mod tests;
