use crate::*;
use serde_json::Value;

#[cfg(test)]
mod tests;

struct Slack;

pub fn connector() -> impl Connector {
    Slack
}

struct Channel {
    team: String,
    id: String,
    name: String,
}

const API: &str = "https://slack.com";
const WEB: &str = "https://app.slack.com";

// Slack can report failures in a successful HTTP response.
fn checked(data: Value) -> Result<Value> {
    match data["ok"].as_bool() {
        Some(true) => Ok(data),
        Some(false) => Err(match data["error"].as_str() {
            Some(
                "invalid_auth" | "not_authed" | "token_expired" | "token_revoked"
                | "account_inactive",
            ) => Error::Reconnect,
            Some(
                "missing_scope" | "no_permission" | "restricted_action" | "channel_not_found"
                | "access_denied",
            ) => Error::Denied,
            Some("ratelimited" | "rate_limited") => Error::Limited,
            Some("service_unavailable" | "request_timeout") => Error::Offline,
            _ => Error::Invalid,
        }),
        None => Err(Error::Invalid),
    }
}

fn valid_id(id: &str, prefix: char) -> bool {
    (2..=64).contains(&id.len())
        && id.starts_with(prefix)
        && id
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

fn public_channel(channel: &Value) -> Result<Option<Resource>> {
    if channel["is_channel"] != true
        || channel["is_private"] != false
        || channel["is_im"] == true
        || channel["is_mpim"] == true
    {
        return Err(Error::Invalid);
    }
    if channel["is_archived"].as_bool().ok_or(Error::Invalid)? {
        return Ok(None);
    }
    let id = channel["id"].as_str().ok_or(Error::Invalid)?;
    let name = channel["name"].as_str().ok_or(Error::Invalid)?;
    if !valid_id(id, 'C') || name.trim().is_empty() || name.chars().any(char::is_control) {
        return Err(Error::Invalid);
    }
    Ok(Some(Resource {
        id: id.into(),
        label: format!("#{name}"),
    }))
}

fn valid_cursor(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 8192
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+/=_-".contains(&b))
}

impl Connector for Slack {
    type Record = Channel;

    fn definition(&self) -> Definition {
        Definition {
            id: "slack.channels",
            version: 1,
            provider: "slack",
            title: "Slack Channels",
            permission: "Read basic information about all public channels in this workspace. Show only channels you select. No message history access.",
            scopes: &["channels:read"],
            links: &[WEB],
            operations: &[
                Operation {
                    name: "conversations.list",
                    phase: Phase::Discover,
                    origin: API,
                    path: "/api/conversations.list",
                    query: &[
                        "types=public_channel",
                        "exclude_archived=true",
                        "limit=50",
                        "cursor",
                    ],
                },
                Operation {
                    name: "conversations.info",
                    phase: Phase::Fetch,
                    origin: API,
                    path: "/api/conversations.info",
                    query: &["channel={resource}"],
                },
            ],
        }
    }

    fn discover(&self, client: &mut dyn Client, cursor: Option<&str>) -> Result<Page<Resource>> {
        client.check()?;
        let response = match cursor {
            Some(c) if valid_cursor(c) => client.get("conversations.list", &[("cursor", c)])?,
            Some(_) => return Err(Error::Invalid),
            None => client.get("conversations.list", &[])?,
        };
        let data = checked(response)?;
        let channels = data["channels"].as_array().ok_or(Error::Invalid)?;
        if channels.len() > 50 {
            return Err(Error::Invalid);
        }
        let mut items = Vec::new();
        for channel in channels {
            client.check()?;
            if let Some(choice) = public_channel(channel)? {
                items.push(choice);
            }
        }
        // Slack applies archive filtering after pagination, so empty pages can continue.
        let next = match data.get("response_metadata") {
            None => None,
            Some(meta) => match meta.as_object().ok_or(Error::Invalid)?.get("next_cursor") {
                None => None,
                Some(Value::String(c)) if c.is_empty() => None,
                Some(Value::String(c)) if valid_cursor(c) && Some(c.as_str()) != cursor => {
                    Some(c.clone())
                }
                _ => return Err(Error::Invalid),
            },
        };
        Ok(Page { items, next })
    }

    fn fetch(
        &self,
        client: &mut dyn Client,
        resource: &str,
        bounds: Bounds,
        cursor: Option<&str>,
    ) -> Result<Page<Channel>> {
        client.check()?;
        if cursor.is_some() || !valid_id(resource, 'C') {
            return Err(Error::Invalid);
        }
        let mut items = Vec::new();
        if bounds.remaining > 0 {
            let data = checked(client.get("conversations.info", &[])?)?;
            let channel = &data["channel"];
            if channel["id"].as_str() != Some(resource) {
                return Err(Error::Denied);
            }
            if let Some(choice) = public_channel(channel)? {
                // Provider policy must bind this context to the authenticated workspace.
                let team = channel["context_team_id"]
                    .as_str()
                    .filter(|id| valid_id(id, 'T'))
                    .ok_or(Error::Invalid)?;
                items.push(Channel {
                    team: team.into(),
                    id: choice.id,
                    name: choice.label,
                });
            }
        }
        Ok(Page { items, next: None })
    }

    fn present(&self, channel: &Channel) -> Display {
        Display {
            title: channel.name.clone(),
            detail: "Slack · Public channel".into(),
        }
    }

    fn act(&self, channel: &Channel) -> Action {
        Action::Open(format!("{WEB}/client/{}/{}", channel.team, channel.id))
    }
}
