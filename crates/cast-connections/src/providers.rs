use super::*;

pub(crate) struct Provider {
    pub id: &'static str,
    pub client: Option<&'static str>,
    pub issuer: String,
    pub authorize: String,
    pub token: String,
    pub identity: &'static str,
    pub revoke: Option<&'static str>,
    pub manual: &'static str,
    pub baseline: &'static [&'static str],
    pub audience: &'static str,
}

// Only public, build-time registration identifiers. No endpoint overrides.
pub(crate) fn provider(id: &str) -> Result<Provider> {
    match id {
        "google" => Ok(Provider {
            id: "google",
            client: if cfg!(test) {
                Some("offline-public-id")
            } else {
                option_env!("AEROCAST_GOOGLE_DESKTOP_ID")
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
    pub fn registration(&self) -> Result<&'static str> {
        self.client
            .filter(|s| !s.trim().is_empty())
            .ok_or(Error::Unsupported)
    }
}

// This independent allowlist is the review boundary, not connector metadata.
pub(crate) fn validate(d: Definition) -> Result<()> {
    let (provider, scopes, origins, links): (&str, &[&str], &[&str], &[&str]) = match d.id {
        "google.calendar" => (
            "google",
            &[
                "https://www.googleapis.com/auth/calendar.calendarlist.readonly",
                "https://www.googleapis.com/auth/calendar.events.readonly",
            ],
            &["https://www.googleapis.com"],
            &[
                "https://calendar.google.com",
                "https://www.google.com",
                "https://meet.google.com",
            ],
        ),
        "google.gmail" => (
            "google",
            &["https://www.googleapis.com/auth/gmail.metadata"],
            &["https://gmail.googleapis.com"],
            &["https://mail.google.com"],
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
