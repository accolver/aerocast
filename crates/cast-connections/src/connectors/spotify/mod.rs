use crate::*;

const LIBRARY: &str = "playlists";
const MAX_OFFSET: usize = 100_000;

struct Spotify;

pub fn connector() -> impl Connector {
    Spotify
}

struct Playlist {
    title: String,
    link: String,
}

impl Playlist {
    fn parse(item: &serde_json::Value) -> Result<Self> {
        let id = item["id"].as_str().ok_or(Error::Invalid)?;
        if id.len() != 22 || !id.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(Error::Invalid);
        }
        let link = format!("https://open.spotify.com/playlist/{id}");
        if item["external_urls"]["spotify"].as_str() != Some(link.as_str()) {
            return Err(Error::Invalid);
        }
        let title = item["name"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or(Error::Invalid)?;
        Ok(Self {
            title: title.into(),
            link,
        })
    }
}

impl Connector for Spotify {
    type Record = Playlist;

    fn definition(&self) -> Definition {
        Definition {
            id: "spotify.playlists",
            version: 1,
            provider: "spotify",
            title: "Spotify Playlists",
            permission: "Read your Spotify profile and playlists you own or follow, including private playlists. Access includes private playlist contents. The view uses playlist names and links only.",
            scopes: &["playlist-read-private"],
            links: &["https://open.spotify.com"],
            operations: &[
                Operation {
                    name: "profile",
                    phase: Phase::Discover,
                    origin: "https://api.spotify.com",
                    path: "/v1/me",
                    query: &[],
                },
                Operation {
                    name: "playlists",
                    phase: Phase::Fetch,
                    origin: "https://api.spotify.com",
                    path: "/v1/me/{resource}",
                    query: &["limit", "offset"],
                },
            ],
        }
    }

    fn discover(&self, c: &mut dyn Client, cursor: Option<&str>) -> Result<Page<Resource>> {
        c.check()?;
        if cursor.is_some() {
            return Err(Error::Invalid);
        }
        let profile = c.get("profile", &[])?;
        c.check()?;
        let account = profile["account_id"]
            .as_str()
            .filter(|id| !id.trim().is_empty())
            .ok_or(Error::Invalid)?;
        let label = profile["display_name"]
            .as_str()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or(account);
        Ok(Page {
            items: vec![Resource {
                id: LIBRARY.into(),
                label: format!("Saved playlists for {label}"),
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
    ) -> Result<Page<Playlist>> {
        c.check()?;
        if resource != LIBRARY {
            return Err(Error::Denied);
        }
        let offset = match cursor {
            None => 0,
            Some(value) => value
                .parse::<usize>()
                .ok()
                .filter(|n| (1..=MAX_OFFSET).contains(n) && n.to_string() == value)
                .ok_or(Error::Invalid)?,
        };
        let limit = bounds.remaining.min(50);
        if limit == 0 {
            return Ok(Page {
                items: vec![],
                next: None,
            });
        }
        let data = c.get(
            "playlists",
            &[
                ("limit", &limit.to_string()),
                ("offset", &offset.to_string()),
            ],
        )?;
        c.check()?;
        let rows = data["items"].as_array().ok_or(Error::Invalid)?;
        if rows.len() > limit || data["offset"] != offset || data["limit"] != limit {
            return Err(Error::Invalid);
        }
        // Only the expected forward offset can leave the adapter, never a provider URL.
        let end = offset + rows.len();
        let next = match data.get("next") {
            Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(url)) if end <= MAX_OFFSET && end > offset => {
                let base = "https://api.spotify.com/v1/me/playlists";
                if url != &format!("{base}?offset={end}&limit={limit}")
                    && url != &format!("{base}?limit={limit}&offset={end}")
                {
                    return Err(Error::Invalid);
                }
                Some(end.to_string())
            }
            _ => return Err(Error::Invalid),
        };
        Ok(Page {
            items: rows.iter().map(Playlist::parse).collect::<Result<_>>()?,
            next,
        })
    }

    fn present(&self, playlist: &Playlist) -> Display {
        Display {
            title: playlist.title.clone(),
            detail: "Spotify playlist".into(),
        }
    }

    fn act(&self, playlist: &Playlist) -> Action {
        Action::Open(playlist.link.clone())
    }
}

#[cfg(test)]
mod tests;
