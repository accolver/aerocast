//! Only presentation fields and an already reviewed destination cross the
//! adapter boundary. All actions for one row share this private snapshot.
use super::*;
use std::sync::Arc;

#[derive(PartialEq, Eq, Zeroize)]
struct Selection {
    grant: String,
    revision: u64,
    resource: String,
}

#[derive(PartialEq, Eq)]
pub(super) struct Record {
    selection: Option<Selection>,
    service: String,
    title: String,
    detail: String,
    field: Option<(&'static str, String)>,
    link: Option<String>,
}

impl Drop for Record {
    fn drop(&mut self) {
        self.selection.zeroize();
        self.title.zeroize();
        self.detail.zeroize();
        if let Some((_, value)) = &mut self.field {
            value.zeroize();
        }
        self.link.zeroize();
    }
}

#[derive(Clone, Copy)]
pub(super) enum Operation {
    Open,
    Details,
    CopyTitle,
    CopyDetail,
    CopyField,
    CopyLink,
}

pub(super) fn connected(
    d: Definition,
    id: &str,
    revision: u64,
    resource: &str,
    label: &str,
    item: Presented,
) -> Row {
    let link = match item.action {
        Action::Open(link) => destination(d, &link).ok().map(|url| url.to_string()),
        Action::None => None,
    };
    let record = Arc::new(Record {
        selection: Some(Selection {
            grant: id.into(),
            revision,
            resource: resource.into(),
        }),
        service: d.id.into(),
        title: clean(&item.display.title),
        detail: clean(&item.display.detail),
        field: item.field.map(|(name, value)| (name, clean(&value))),
        link,
    });
    record
        .summary(&format!("{label} · {}", record.detail))
        .with_icon(feature_icon(d.id))
}

pub(super) fn local(service: &str, title: &str, detail: &str, link: Option<String>) -> Row {
    Arc::new(Record {
        selection: None,
        service: service.into(),
        title: clean(title),
        detail: clean(detail),
        field: None,
        link,
    })
    .summary(detail)
}

impl Record {
    #[cfg(test)]
    pub(super) fn target(&self) -> Option<&str> {
        self.link.as_deref()
    }

    pub(super) fn grant_id(&self) -> Option<&str> {
        self.selection.as_ref().map(|s| s.grant.as_str())
    }

    fn title_label(&self) -> &'static str {
        match self.service.as_str() {
            "google.gmail" | "microsoft.mail" | "fastmail.mail" => "Copy subject",
            "google.tasks" | "microsoft.todo" | "basecamp.todos" | "asana" => "Copy task",
            "google.drive" | "microsoft.onedrive" | "dropbox.files" | "box-file" => {
                "Copy file name"
            }
            "google.chat" => "Copy space name",
            "slack.channels" => "Copy channel name",
            "discord.guilds" => "Copy server name",
            "cloudflare.zones" => "Copy zone name",
            "spotify.playlists" => "Copy playlist name",
            "trello.cards" => "Copy card name",
            "salesforce.recent" => "Copy record name",
            "zoom.meetings" => "Copy meeting topic",
            "circleci.failures" => "Copy branch and workflow",
            "linear.issues" => "Copy issue",
            _ => "Copy title",
        }
    }

    fn detail_label(&self) -> Option<&'static str> {
        Some(match self.service.as_str() {
            "google.gmail" | "microsoft.mail" => "Copy message details",
            "fastmail.mail" => "Copy sender",
            "airtable.records" => "Copy table name",
            "microsoft.onenote" => "Copy page location",
            "google.tasks" => "Copy schedule",
            "zoom.meetings" => "Copy start time",
            "github.work"
            | "gitlab.activity"
            | "azure_devops.assigned"
            | "azure_devops.reviews"
            | "sentry.issues" => "Copy work details",
            "google.drive" | "microsoft.onedrive" | "dropbox.files" => "Copy file details",
            "pagerduty.responders"
            | "circleci.failures"
            | "microsoft.teams"
            | "microsoft.sharepoint" => "Copy details",
            _ => return None,
        })
    }

    pub(super) fn copy_value(&self, op: Operation) -> Option<&str> {
        match op {
            Operation::CopyTitle => Some(self.title.as_str()),
            Operation::CopyDetail => self.detail_label().map(|_| self.detail.as_str()),
            Operation::CopyField => self.field.as_ref().map(|(_, v)| v.as_str()),
            // Meeting credentials, custom schemes and signed links are open-only.
            Operation::CopyLink => self.link.as_deref().filter(|link| {
                matches!(
                    self.service.as_str(),
                    "github.work"
                        | "gitlab.activity"
                        | "azure_devops.assigned"
                        | "azure_devops.reviews"
                        | "sentry.issues"
                        | "basecamp.todos"
                        | "airtable.records"
                        | "trello.cards"
                        | "cal_com.booking_links"
                        | "slack.channels"
                        | "discord.guilds"
                        | "google.drive"
                        | "spotify.playlists"
                        | "google.youtube"
                        | "jira"
                        | "confluence"
                        | "notion-page"
                        | "notion-database"
                        | "box-file"
                        | "box-folder"
                        | "bitbucket"
                        | "figma"
                        | "figjam"
                        | "miro"
                        | "zendesk"
                        | "freshdesk"
                        | "intercom"
                        | "clickup"
                        | "coda"
                ) && link.starts_with("https://")
                    && !link.contains(['?', '#'])
                    && link.len() <= 4096
            }),
            Operation::Open | Operation::Details => None,
        }
        .filter(|value| !value.trim().is_empty())
    }

    fn command(self: &Arc<Self>, op: Operation) -> Command {
        Command::Record(self.clone(), op)
    }

    fn summary(self: &Arc<Self>, subtitle: &str) -> Row {
        let mut result = if self.link.is_some() {
            let mut r = row(
                &self.title,
                subtitle,
                "Open in app",
                self.command(Operation::Open),
            );
            r.alternatives
                .push(("View details", Intent(self.command(Operation::Details))));
            r
        } else {
            row(
                &self.title,
                subtitle,
                "View details",
                self.command(Operation::Details),
            )
        };
        for (label, op) in [
            (Some(self.title_label()), Operation::CopyTitle),
            (
                self.field.as_ref().map(|(label, _)| *label),
                Operation::CopyField,
            ),
            (self.detail_label(), Operation::CopyDetail),
            (Some("Copy link"), Operation::CopyLink),
        ] {
            if let Some(label) = label.filter(|_| self.copy_value(op).is_some()) {
                result.alternatives.push((label, Intent(self.command(op))));
            }
        }
        result
    }

    pub(super) fn execute(
        self: &Arc<Self>,
        op: Operation,
        grant: Option<(&Grant, Definition)>,
        cancelled: &dyn Fn() -> bool,
        open: &dyn Fn(&str) -> Result<()>,
    ) -> Result<Vec<Row>> {
        let (back, group) = match (&self.selection, grant) {
            (Some(s), Some((g, d))) => {
                if d.id != self.service
                    || !g.matches(&provider(d.provider)?, d)
                    || g.revision != s.revision
                    || !g.selected.contains(&s.resource)
                {
                    return Err(Error::Denied);
                }
                if let Some(link) = &self.link {
                    destination(d, link)?;
                }
                (Read(s.grant.clone()), d.title)
            }
            (None, None) => {
                // Local exports and bookmarks can change while a view is open.
                if !shortcuts::rows()?
                    .iter()
                    .any(|r| matches!(&r.intent.0, Command::Record(current, _) if current == self))
                {
                    return Err(Error::Denied);
                }
                (Local, "Local shortcuts")
            }
            _ => return Err(Error::Denied),
        };
        if cancelled() {
            return Err(Error::Cancelled);
        }
        match op {
            Operation::Open => open(self.link.as_deref().ok_or(Error::Denied)?)?,
            Operation::Details => {}
            _ if self.copy_value(op).is_none() => return Err(Error::Denied),
            _ => {}
        }
        let mut rows = vec![];
        let summary = self.summary(&self.detail);
        if self.link.is_some() {
            rows.push(
                row(&self.title, &self.detail, summary.action, summary.intent.0).in_group(group),
            );
        }
        for (label, intent) in summary.alternatives {
            if let Command::Record(_, action) = &intent.0
                && let Some(value) = self.copy_value(*action)
            {
                // Keep destinations behind the opaque intent, even in detail.
                let text = if matches!(action, Operation::CopyLink) {
                    &self.title
                } else {
                    value
                };
                let subtitle = if matches!(action, Operation::CopyTitle) {
                    self.detail.as_str()
                } else {
                    label
                };
                rows.push(
                    row(text, subtitle, label, intent.0)
                        .in_group(group)
                        .with_icon("copy"),
                );
            }
        }
        rows.push(row("Back to results", group, "Back", back));
        Ok(rows)
    }
}

impl Session {
    /// Release a copy value only after the same checks as a detail/open action.
    pub fn run_action(
        &mut self,
        db: &mut Store,
        intent: Intent,
        cancelled: &dyn Fn() -> bool,
        open: &dyn Fn(&str) -> Result<()>,
        copy: impl FnOnce(Zeroizing<String>),
    ) -> Result<Vec<Row>> {
        let pending = match &intent.0 {
            Command::Record(record, op) => Some((record.clone(), *op)),
            _ => None,
        };
        let rows = self.run(db, intent, cancelled, open)?;
        if let Some((record, op)) = pending
            && let Some(value) = record.copy_value(op)
        {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            copy(Zeroizing::new(value.to_owned()));
        }
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_reviewed_plain_links_are_copyable() {
        for (service, link, allowed) in [
            ("jira", "https://example.atlassian.net/browse/ABC-1", true),
            (
                "jira",
                "https://example.atlassian.net/?token=private",
                false,
            ),
            ("webex", "https://example.webex.com/join/private", false),
            ("todoist", "todoist://today", false),
        ] {
            let r = local(service, "Title", "Metadata", Some(link.into()));
            let Command::Record(record, Operation::Open) = r.intent.0 else {
                panic!("expected open");
            };
            assert_eq!(record.link.as_deref(), Some(link));
            assert_eq!(
                record.copy_value(Operation::CopyLink),
                allowed.then_some(link)
            );
            assert_eq!(
                r.alternatives
                    .iter()
                    .any(|(label, _)| *label == "Copy link"),
                allowed
            );
        }
    }
}
