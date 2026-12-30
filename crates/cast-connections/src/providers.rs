use super::*;

pub(crate) struct Registration {
    pub client_id: &'static str,
    pub client_secret: Option<&'static str>,
}

pub(crate) struct Provider {
    pub id: &'static str,
    pub client: Option<&'static str>,
    pub client_secret: Option<&'static str>,
    pub issuer: String,
    pub authorize: String,
    pub token: String,
    pub identity: &'static str,
    pub revoke: Option<&'static str>,
    pub manual: &'static str,
    pub baseline: &'static [&'static str],
    pub audience: &'static str,
}

// Build-time desktop client identifiers. No endpoint overrides or confidential server secrets.
// Google Desktop OAuth clients require their non-confidential client_secret on /token requests.
pub(crate) fn provider(id: &str) -> Result<Provider> {
    match id {
        "google" => Ok(Provider {
            id: "google",
            client: if cfg!(test) {
                Some("offline-public-id")
            } else {
                option_env!("AEROCAST_GOOGLE_DESKTOP_ID")
            },
            client_secret: if cfg!(test) {
                Some("offline-public-secret")
            } else {
                option_env!("AEROCAST_GOOGLE_DESKTOP_SECRET")
            },
            issuer: "https://accounts.google.com".into(),
            authorize: "https://accounts.google.com/o/oauth2/v2/auth".into(),
            token: "https://oauth2.googleapis.com/token".into(),
            identity: "https://openidconnect.googleapis.com/v1/userinfo",
            revoke: Some("https://oauth2.googleapis.com/revoke"),
            manual: "https://myaccount.google.com/connections",
            baseline: &["openid", "email"],
            audience: "googleapis",
        }),
        "spotify" => Ok(Provider {
            id: "spotify",
            client: option_env!("AEROCAST_SPOTIFY_DESKTOP_ID"),
            client_secret: None,
            issuer: "https://accounts.spotify.com".into(),
            authorize: "https://accounts.spotify.com/authorize".into(),
            token: "https://accounts.spotify.com/api/token".into(),
            identity: "https://api.spotify.com/v1/me",
            revoke: None,
            manual: "https://www.spotify.com/account/apps/",
            baseline: &[],
            audience: "api.spotify.com",
        }),
        "microsoft" => {
            // A tenant-specific authority avoids accepting an unverified tenant claim.
            let tenant = option_env!("AEROCAST_MICROSOFT_TENANT").unwrap_or("");
            let valid = tenant.len() == 36
                && tenant.bytes().enumerate().all(|(i, b)| {
                    if matches!(i, 8 | 13 | 18 | 23) {
                        b == b'-'
                    } else {
                        b.is_ascii_hexdigit()
                    }
                });
            let base = format!("https://login.microsoftonline.com/{tenant}");
            Ok(Provider {
                id: "microsoft",
                client: option_env!("AEROCAST_MICROSOFT_DESKTOP_ID").filter(|_| valid),
                client_secret: None,
                issuer: format!("{base}/v2.0"),
                authorize: format!("{base}/oauth2/v2.0/authorize"),
                token: format!("{base}/oauth2/v2.0/token"),
                identity: "https://graph.microsoft.com/v1.0/me?$select=id,userPrincipalName",
                revoke: None,
                manual: "https://myapplications.microsoft.com/",
                baseline: &["User.Read", "offline_access"],
                audience: "graph.microsoft.com",
            })
        }
        _ => Err(Error::Unsupported),
    }
}

impl Provider {
    pub fn registration(&self) -> Result<Registration> {
        let client_id = self
            .client
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or(Error::Unsupported)?;
        let client_secret = self.client_secret.map(str::trim).filter(|s| !s.is_empty());
        if self.id == "google" && client_secret.is_none() {
            return Err(Error::Unsupported);
        }
        Ok(Registration {
            client_id,
            client_secret,
        })
    }
}

fn tenant_links(drive: bool) -> Result<&'static [&'static str]> {
    const DRIVE: &[&str] = option_env!("AEROCAST_ONEDRIVE_ORIGIN").as_slice();
    const SITES: &[&str] = option_env!("AEROCAST_SHAREPOINT_ORIGIN").as_slice();
    let (links, suffix) = if drive {
        (DRIVE, "-my.sharepoint.com")
    } else {
        (SITES, ".sharepoint.com")
    };
    if drive && links.is_empty() {
        return Ok(links); // Folder reads do not need an open action.
    }
    let tenant = links
        .first()
        .and_then(|s| s.strip_prefix("https://"))
        .and_then(|s| s.strip_suffix(suffix))
        .ok_or(Error::Unsupported)?;
    if !(1..=63).contains(&tenant.len())
        || tenant.starts_with('-')
        || tenant.ends_with('-')
        || (!drive && tenant.ends_with("-my"))
        || !tenant
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err(Error::Unsupported);
    }
    Ok(links)
}

// This independent allowlist is the review boundary, not connector metadata.
pub(crate) fn validate(d: Definition) -> Result<()> {
    const GRAPH: &[&str] = &["https://graph.microsoft.com"];
    let (provider, scopes, origins, links): (&str, &[&str], &[&str], &[&str]) = match d.id {
        "google.calendar" if d.version == 2 => (
            "google",
            &[
                "https://www.googleapis.com/auth/calendar.calendarlist.readonly",
                "https://www.googleapis.com/auth/calendar.events",
            ],
            &["https://www.googleapis.com"],
            &[],
        ),
        "google.calendar" | "google.meet" => (
            "google",
            &[
                "https://www.googleapis.com/auth/calendar.calendarlist.readonly",
                "https://www.googleapis.com/auth/calendar.events.readonly",
            ],
            &["https://www.googleapis.com"],
            if d.id == "google.meet" {
                &["https://meet.google.com"]
            } else {
                &[]
            },
        ),
        "google.gmail" => (
            "google",
            &["https://www.googleapis.com/auth/gmail.metadata"],
            &["https://gmail.googleapis.com"],
            &["https://mail.google.com"],
        ),
        "google.tasks" => (
            "google",
            &["https://www.googleapis.com/auth/tasks.readonly"],
            &["https://tasks.googleapis.com"],
            &[],
        ),
        "google.drive" => (
            "google",
            &["https://www.googleapis.com/auth/drive.metadata.readonly"],
            &["https://www.googleapis.com"],
            &["https://docs.google.com", "https://drive.google.com"],
        ),
        "google.youtube" => (
            "google",
            &["https://www.googleapis.com/auth/youtube.readonly"],
            &["https://youtube.googleapis.com"],
            &["https://www.youtube.com"],
        ),
        "microsoft.todo" => ("microsoft", &["Tasks.Read"], GRAPH, &[]),
        "microsoft.onenote" => ("microsoft", &["Notes.Read"], GRAPH, &[]),
        "microsoft.teams" => (
            "microsoft",
            &["Team.ReadBasic.All", "Channel.ReadBasic.All"],
            GRAPH,
            &["https://teams.microsoft.com"],
        ),
        "microsoft.onedrive" => ("microsoft", &["Files.Read"], GRAPH, tenant_links(true)?),
        "microsoft.sharepoint" => (
            "microsoft",
            &["Sites.Read.All"],
            GRAPH,
            tenant_links(false)?,
        ),
        "spotify.playlists" => (
            "spotify",
            &["playlist-read-private"],
            &["https://api.spotify.com"],
            &["https://open.spotify.com"],
        ),
        "microsoft.calendar" => (
            "microsoft",
            &["Calendars.ReadBasic"],
            &["https://graph.microsoft.com"],
            &[
                "https://outlook.office.com",
                "https://outlook.office365.com",
                "https://outlook.live.com",
            ],
        ),
        "microsoft.mail" => (
            "microsoft",
            &["Mail.ReadBasic"],
            &["https://graph.microsoft.com"],
            &[
                "https://outlook.office.com",
                "https://outlook.office365.com",
                "https://outlook.live.com",
            ],
        ),
        _ => return Err(Error::Unsupported),
    };
    if d.version == 0
        || d.provider != provider
        || d.scopes.len() != scopes.len()
        || !scopes.iter().all(|s| d.scopes.contains(s))
        || d.links.iter().any(|s| !links.contains(s))
        || d.permission.trim().is_empty()
        || d.title.trim().is_empty()
        || ![Phase::Discover, Phase::Fetch]
            .iter()
            .all(|phase| d.operations.iter().any(|o| o.phase == *phase))
    {
        return Err(Error::Invalid);
    }
    let mut names = std::collections::HashSet::new();
    for op in d.operations {
        if d.id == "google.gmail" {
            let required: &[&str] = match (op.phase, op.path) {
                (Phase::Discover, "/gmail/v1/users/me/labels") => &["fields=labels(id,name)"],
                (Phase::Fetch, "/gmail/v1/users/me/messages") => {
                    &["labelIds={resource}", "fields=messages(id),nextPageToken"]
                }
                (Phase::Fetch, "/gmail/v1/users/me/messages/{message}") => &[
                    "format=metadata",
                    "fields=id,threadId,labelIds,internalDate,payload(headers)",
                    "metadataHeaders=From",
                    "metadataHeaders=Subject",
                ],
                _ => return Err(Error::Denied),
            };
            if !required.iter().all(|k| op.query.contains(k))
                || op.query.iter().any(|q| {
                    !required.contains(q)
                        && !matches!(*q, "pageToken" | "maxResults" | "metadataHeaders=Date")
                })
            {
                return Err(Error::Denied);
            }
        }
        if op.name.is_empty()
            || !names.insert(op.name)
            || !origins.contains(&op.origin)
            || !op.path.starts_with('/')
            || op.path.contains('?')
            || op.path.contains(['#', '\\', '%'])
            || op
                .path
                .split('/')
                .skip(1)
                .any(|s| matches!(s, "" | "." | ".."))
            || (op.phase == Phase::Discover
                && (op.path.contains("{resource}")
                    || op.query.iter().any(|q| q.contains("{resource}"))))
            || (op.phase == Phase::Fetch
                && !op.path.split('/').any(|part| part == "{resource}")
                && !op.query.iter().any(|q| q.ends_with("={resource}"))
                && !(d.id == "google.gmail" && op.path == "/gmail/v1/users/me/messages/{message}"))
        {
            return Err(Error::Invalid);
        }
    }
    Ok(())
}
