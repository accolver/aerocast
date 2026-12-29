use crate::*;
use serde::Deserialize;

#[cfg(test)]
mod tests;

const API: &str = "https://youtube.googleapis.com";

struct YouTube;

pub fn connector() -> impl Connector {
    YouTube
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct List<T> {
    items: Vec<T>,
    next_page_token: Option<String>,
}

#[derive(Deserialize)]
struct Named<T> {
    id: String,
    snippet: T,
}

#[derive(Deserialize)]
struct Title {
    title: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Owner {
    channel_id: String,
    title: String,
}

#[derive(Deserialize)]
struct Subscription {
    snippet: SubscriptionInfo,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SubscriptionInfo {
    #[serde(flatten)]
    owner: Owner,
    resource_id: Channel,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Channel {
    kind: String,
    channel_id: String,
}

enum Target {
    Playlist(String),
    Channel(String),
}

struct Entry {
    title: String,
    target: Target,
}

fn identifier(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn channel(id: &str) -> bool {
    id.len() == 24 && id.starts_with("UC") && identifier(id)
}

fn title(value: String) -> Result<String> {
    if value.trim().is_empty() || value.chars().any(char::is_control) {
        return Err(Error::Invalid);
    }
    Ok(value)
}

impl Owner {
    fn entry(self, selected: &str, target: Target) -> Result<Entry> {
        if self.channel_id != selected {
            return Err(Error::Denied);
        }
        Ok(Entry {
            title: title(self.title)?,
            target,
        })
    }
}

fn token(value: &str) -> Result<()> {
    if value.is_empty()
        || value.len() > 8192
        || value.contains("://")
        || !value.bytes().all(|b| b.is_ascii_graphic())
    {
        return Err(Error::Invalid);
    }
    Ok(())
}

fn list<T: serde::de::DeserializeOwned>(
    c: &mut dyn Client,
    operation: &str,
    limit: usize,
    cursor: Option<&str>,
) -> Result<List<T>> {
    c.check()?;
    let size = limit.to_string();
    let mut params = vec![("maxResults", size.as_str())];
    if let Some(value) = cursor {
        token(value)?;
        params.push(("pageToken", value));
    }
    let data = c.get(operation, &params)?;
    c.check()?;
    let page: List<T> = serde_json::from_value(data).map_err(|_| Error::Invalid)?;
    if page.items.len() > limit {
        return Err(Error::Invalid);
    }
    if let Some(next) = page.next_page_token.as_deref() {
        token(next)?;
        if Some(next) == cursor {
            return Err(Error::Invalid);
        }
    }
    Ok(page)
}

impl Connector for YouTube {
    type Record = Entry;

    fn definition(&self) -> Definition {
        Definition {
            id: "google.youtube",
            version: 1,
            provider: "google",
            title: "YouTube playlists and subscriptions",
            permission: "View your YouTube account, including private data beyond the selected channels. AeroCast lists only their own playlists and subscribed channels.",
            scopes: &["https://www.googleapis.com/auth/youtube.readonly"],
            links: &["https://www.youtube.com"],
            operations: &[
                Operation {
                    name: "channels",
                    phase: Phase::Discover,
                    origin: API,
                    path: "/youtube/v3/channels",
                    query: &[
                        "part=snippet",
                        "mine=true",
                        "fields=nextPageToken,items(id,snippet/title)",
                        "maxResults",
                        "pageToken",
                    ],
                },
                Operation {
                    name: "playlists",
                    phase: Phase::Fetch,
                    origin: API,
                    path: "/youtube/v3/playlists",
                    query: &[
                        "part=snippet",
                        "channelId={resource}",
                        "fields=nextPageToken,items(id,snippet(channelId,title))",
                        "maxResults",
                        "pageToken",
                    ],
                },
                Operation {
                    name: "subscriptions",
                    phase: Phase::Fetch,
                    origin: API,
                    path: "/youtube/v3/subscriptions",
                    query: &[
                        "part=snippet",
                        "channelId={resource}",
                        "fields=nextPageToken,items(snippet(channelId,title,resourceId(kind,channelId)))",
                        "maxResults",
                        "pageToken",
                    ],
                },
            ],
        }
    }

    fn discover(&self, c: &mut dyn Client, cursor: Option<&str>) -> Result<Page<Resource>> {
        let page = list::<Named<Title>>(c, "channels", 50, cursor)?;
        let items = page
            .items
            .into_iter()
            .map(|item| {
                if !channel(&item.id) {
                    return Err(Error::Invalid);
                }
                Ok(Resource {
                    id: item.id,
                    label: title(item.snippet.title)?,
                })
            })
            .collect::<Result<_>>()?;
        Ok(Page {
            items,
            next: page.next_page_token,
        })
    }

    fn fetch(
        &self,
        c: &mut dyn Client,
        resource: &str,
        bounds: Bounds,
        cursor: Option<&str>,
    ) -> Result<Page<Entry>> {
        if !channel(resource) {
            return Err(Error::Invalid);
        }
        let mut items = Vec::new();
        let remaining = bounds.remaining.min(50);
        if remaining == 0 {
            return Ok(Page { items, next: None });
        }
        // On the first page both lists are active. Thereafter None means exhausted.
        let (mut playlists, mut subscriptions): (Option<String>, Option<String>) = match cursor {
            None => (None, None),
            Some(value) => serde_json::from_str(value).map_err(|_| Error::Invalid)?,
        };
        if cursor.is_none() || playlists.is_some() {
            // Reserve space for subscriptions even when there are many playlists.
            let limit = if cursor.is_none() || subscriptions.is_some() {
                remaining.div_ceil(2)
            } else {
                remaining
            };
            let page = list::<Named<Owner>>(c, "playlists", limit, playlists.as_deref())?;
            for item in page.items {
                if !identifier(&item.id) {
                    return Err(Error::Invalid);
                }
                items.push(item.snippet.entry(resource, Target::Playlist(item.id))?);
            }
            playlists = page.next_page_token;
        }
        if items.len() < remaining && (cursor.is_none() || subscriptions.is_some()) {
            let page = list::<Subscription>(
                c,
                "subscriptions",
                remaining - items.len(),
                subscriptions.as_deref(),
            )?;
            for item in page.items {
                let target = item.snippet.resource_id;
                if target.kind != "youtube#channel" || !channel(&target.channel_id) {
                    return Err(Error::Invalid);
                }
                items.push(
                    item.snippet
                        .owner
                        .entry(resource, Target::Channel(target.channel_id))?,
                );
            }
            subscriptions = page.next_page_token;
        }
        let next = if items.len() < remaining && (playlists.is_some() || subscriptions.is_some()) {
            Some(serde_json::to_string(&(playlists, subscriptions)).map_err(|_| Error::Invalid)?)
        } else {
            None
        };
        Ok(Page { items, next })
    }

    fn present(&self, record: &Entry) -> Display {
        Display {
            title: record.title.clone(),
            detail: match record.target {
                Target::Playlist(_) => "Owned playlist",
                Target::Channel(_) => "Subscribed channel",
            }
            .into(),
        }
    }

    fn act(&self, record: &Entry) -> Action {
        Action::Open(match &record.target {
            Target::Playlist(id) => format!("https://www.youtube.com/playlist?list={id}"),
            Target::Channel(id) => format!("https://www.youtube.com/channel/{id}"),
        })
    }
}
