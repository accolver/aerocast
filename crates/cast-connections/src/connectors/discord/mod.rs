use crate::*;

#[cfg(test)]
mod tests;

struct Discord;

struct Guild {
    id: u64,
    name: String,
}

pub fn connector() -> impl Connector {
    Discord
}

const ORIGIN: &str = "https://discord.com";
const GUILDS: &str = "/api/v10/users/@me/guilds";

fn decimal(raw: &str) -> Result<u64> {
    let n = raw.parse::<u64>().map_err(|_| Error::Invalid)?;
    if n.to_string() != raw {
        return Err(Error::Invalid);
    }
    Ok(n)
}

fn guilds(c: &mut dyn Client, operation: &str) -> Result<Vec<Guild>> {
    c.check()?;
    let data = c.get(operation, &[])?;
    c.check()?;
    let list = data.as_array().ok_or(Error::Invalid)?;
    // Discord caps user accounts at 200 memberships. Neither operation pages.
    if list.len() > 200 {
        return Err(Error::Invalid);
    }
    let mut seen = std::collections::HashSet::new();
    list.iter()
        .map(|g| {
            let id = decimal(g["id"].as_str().ok_or(Error::Invalid)?)?;
            let name = g["name"].as_str().ok_or(Error::Invalid)?.trim();
            if id == 0 || !seen.insert(id) || name.is_empty() || name.chars().any(char::is_control)
            {
                return Err(Error::Invalid);
            }
            Ok(Guild {
                id,
                name: name.into(),
            })
        })
        .collect()
}

impl Connector for Discord {
    type Record = Guild;

    fn definition(&self) -> Definition {
        Definition {
            id: "discord.guilds",
            version: 1,
            provider: "discord",
            title: "Favorite Discord Servers",
            permission: "Read your basic profile and basic information about all your servers. Only selected servers appear. No chat history.",
            scopes: &["guilds"],
            links: &[ORIGIN],
            operations: &[
                Operation {
                    name: "guilds",
                    phase: Phase::Discover,
                    origin: ORIGIN,
                    path: GUILDS,
                    query: &["limit=200"],
                },
                Operation {
                    name: "membership",
                    phase: Phase::Fetch,
                    origin: ORIGIN,
                    path: GUILDS,
                    query: &["after={resource}", "limit=200"],
                },
            ],
        }
    }

    fn discover(&self, c: &mut dyn Client, cursor: Option<&str>) -> Result<Page<Resource>> {
        if cursor.is_some() {
            return Err(Error::Invalid);
        }
        let items = guilds(c, "guilds")?
            .into_iter()
            .map(|g| Resource {
                // `guilds` only grants a list. Bind the broker's selector to
                // the exclusive lower bound immediately before this snowflake.
                id: (g.id - 1).to_string(),
                label: g.name,
            })
            .collect();
        Ok(Page { items, next: None })
    }

    fn fetch(
        &self,
        c: &mut dyn Client,
        resource: &str,
        bounds: Bounds,
        cursor: Option<&str>,
    ) -> Result<Page<Guild>> {
        if cursor.is_some() {
            return Err(Error::Invalid);
        }
        let target = decimal(resource)?.checked_add(1).ok_or(Error::Invalid)?;
        let mut items = Vec::new();
        // Never substitute a neighboring guild if this account left the server.
        if bounds.remaining > 0
            && let Some(guild) = guilds(c, "membership")?
                .into_iter()
                .find(|g| g.id == target)
        {
            items.push(guild);
        }
        Ok(Page { items, next: None })
    }

    fn present(&self, guild: &Guild) -> Display {
        Display {
            title: guild.name.clone(),
            detail: "Discord server".into(),
        }
    }

    fn act(&self, guild: &Guild) -> Action {
        Action::Open(format!("{ORIGIN}/channels/{}", guild.id))
    }
}
