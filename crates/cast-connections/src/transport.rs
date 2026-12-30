use super::*;
use serde_json::Value;
use std::{
    io::Read,
    time::{Duration, SystemTime},
};
use url::Url;
use zeroize::Zeroizing;

pub(crate) enum Request<'a> {
    Get(&'a str),
    InsertEvent(&'a str, &'a Value),
    Form(&'a [(&'a str, &'a str)]),
}
pub(crate) trait Transport {
    fn send(&mut self, url: Url, request: Request<'_>) -> Result<Value>;
    fn retry_after(&self) -> Duration {
        Duration::ZERO
    }
}

pub(crate) struct Direct {
    client: reqwest::blocking::Client,
    pub retry: Duration,
}
impl Direct {
    pub fn new() -> Result<Self> {
        let client = reqwest::blocking::Client::builder()
            .https_only(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(4))
            .timeout(Duration::from_secs(12))
            .user_agent("AeroCast")
            .build()
            .map_err(|_| Error::Offline)?;
        Ok(Self {
            client,
            retry: Duration::ZERO,
        })
    }
}
impl Transport for Direct {
    fn retry_after(&self) -> Duration {
        self.retry
    }
    fn send(&mut self, url: Url, request: Request<'_>) -> Result<Value> {
        let auth = matches!(request, Request::Form(_));
        let response = match request {
            Request::Get(token) => self.client.get(url).bearer_auth(token),
            Request::InsertEvent(token, event) => self
                .client
                .post(url)
                .bearer_auth(token)
                .header("Content-Type", "application/json")
                .body(event.to_string()),
            Request::Form(fields) => self.client.post(url).form(fields),
        }
        .send()
        .map_err(|_| Error::Offline)?;
        match response.status().as_u16() {
            200..=299 => (),
            400 if auth => (),
            401 => return Err(Error::Reconnect),
            403 => return Err(Error::Denied),
            429 => {
                self.retry = response
                    .headers()
                    .get("retry-after")
                    .and_then(|h| h.to_str().ok())
                    .and_then(|s| {
                        s.parse().ok().map(Duration::from_secs).or_else(|| {
                            httpdate::parse_http_date(s)
                                .ok()?
                                .duration_since(SystemTime::now())
                                .ok()
                        })
                    })
                    .unwrap_or(Duration::from_secs(60));
                return Err(Error::Limited);
            }
            500..=599 => return Err(Error::Offline),
            status => {
                tracing::warn!(status, auth, reason = "unexpected_http_status");
                return Err(Error::Invalid);
            }
        }
        let success = response.status().is_success();
        let max = if auth { 65536 } else { 2_097_152 };
        let mut bytes = Zeroizing::new(Vec::new());
        response
            .take(max + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| Error::Offline)?;
        if bytes.len() > max as usize {
            tracing::warn!(auth, reason = "response_too_large");
            return Err(Error::Invalid);
        }
        if success && bytes.is_empty() {
            return Ok(Value::Null);
        }
        let data: Value = serde_json::from_slice(&bytes).map_err(|_| {
            tracing::warn!(auth, reason = "response_not_json");
            Error::Invalid
        })?;
        if !success || data.get("error").is_some() {
            return Err(if data["error"] == "invalid_grant" {
                Error::Reconnect
            } else {
                Error::Denied
            });
        }
        Ok(data)
    }
}

pub(crate) fn destination(d: Definition, link: &str) -> Result<Url> {
    let url = Url::parse(link).map_err(|_| Error::Invalid)?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || !d
            .links
            .contains(&url.origin().ascii_serialization().as_str())
    {
        return Err(Error::Denied);
    }
    Ok(url)
}

pub(crate) struct Scoped<'a> {
    pub spec: Definition,
    // None permits discovery only. Some is a single already-selected resource.
    pub resource: Option<&'a str>,
    pub children: std::collections::HashSet<String>,
    pub cancelled: &'a dyn Fn() -> bool,
    pub read: &'a mut dyn FnMut(Url) -> Result<Value>,
}
impl Client for Scoped<'_> {
    fn check(&self) -> Result<()> {
        if (self.cancelled)() {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }
    fn get(&mut self, name: &str, params: &[(&str, &str)]) -> Result<Value> {
        self.check()?;
        let phase = if self.resource.is_some() {
            Phase::Fetch
        } else {
            Phase::Discover
        };
        let op = self
            .spec
            .operations
            .iter()
            .find(|o| o.name == name && o.phase == phase)
            .ok_or(Error::Denied)?;
        let mut url = Url::parse(op.origin).map_err(|_| Error::Invalid)?;
        let mut args = std::collections::BTreeMap::new();
        for &(k, v) in params {
            if k == "resource"
                || args.insert(k, v).is_some()
                || v.len() > 8192
                || v.contains("://")
                || (self.spec.id == "google.gmail"
                    && k == "maxResults"
                    && !matches!(v.parse::<u32>(), Ok(1..=50)))
            {
                return Err(Error::Invalid);
            }
        }
        if let Some(id) = self.resource {
            args.insert("resource", id);
        }
        // Gmail's metadata endpoint accepts only a message ID. Bind each
        // lookup to the preceding selected-label list in this scoped client.
        if self.spec.id == "google.gmail" && op.path == "/gmail/v1/users/me/messages/{message}" {
            if !args
                .get("message")
                .is_some_and(|id| self.children.contains(*id))
            {
                return Err(Error::Denied);
            }
            args.remove("resource");
        }
        {
            let mut path = url.path_segments_mut().map_err(|_| Error::Invalid)?;
            path.clear();
            for part in op.path.split('/').skip(1) {
                let segment =
                    if let Some(key) = part.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
                        args.remove(key).ok_or(Error::Denied)?
                    } else {
                        part
                    };
                if matches!(segment, "" | "." | "..")
                    || segment.contains(['\\', '/', '%'])
                    || segment.chars().any(char::is_control)
                {
                    return Err(Error::Invalid);
                }
                path.push(segment);
            }
        }
        for &key in op.query {
            if let Some((key, value)) = key.split_once('=') {
                let value = if value == "{resource}" {
                    args.remove("resource").ok_or(Error::Denied)?
                } else {
                    value
                };
                url.query_pairs_mut().append_pair(key, value);
            } else if let Some(value) = args.remove(key) {
                url.query_pairs_mut().append_pair(key, value);
            }
        }
        if !args.is_empty() {
            return Err(Error::Denied);
        }
        let value = (self.read)(url)?;
        self.check()?;
        if self.spec.id == "google.gmail" && op.path == "/gmail/v1/users/me/messages" {
            self.children.clear();
            if let Some(list) = value["messages"].as_array() {
                self.children.extend(
                    list.iter()
                        .take(50)
                        .filter_map(|m| m["id"].as_str().map(str::to_owned)),
                );
            }
        }
        Ok(value)
    }
}
