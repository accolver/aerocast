//! Explicitly selected local inputs. No grant, remote discovery or catalog rows.
use super::*;
use crate::local::*;
use std::{fs::File, io::Read, path::PathBuf};

const BOOKMARKS: &str = "AEROCAST_LOCAL_SHORTCUTS";
const TASKS: &str = "AEROCAST_ASANA_EXPORT";

pub(super) fn configured() -> bool {
    [BOOKMARKS, TASKS]
        .iter()
        .any(|key| std::env::var_os(key).is_some())
}

fn read(key: &str, limit: usize) -> Result<Option<Zeroizing<Vec<u8>>>> {
    let Some(path) = std::env::var_os(key).map(PathBuf::from) else {
        return Ok(None);
    };
    if !path.is_absolute() || !path.is_file() {
        return Err(Error::Invalid);
    }
    let mut data = Zeroizing::new(Vec::new());
    File::open(path)
        .map_err(|_| Error::Denied)?
        .take(limit as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|_| Error::Invalid)?;
    if data.len() > limit {
        return Err(Error::Invalid);
    }
    Ok(Some(data))
}

pub(super) fn rows() -> Result<Vec<Row>> {
    let mut rows = vec![row("Manage Connections", "Local shortcuts", "Back", Manage)];
    if let Some(data) = read(BOOKMARKS, 256 * 1024)? {
        let entries: Vec<Vec<String>> =
            serde_json::from_slice(&data).map_err(|_| Error::Invalid)?;
        if entries.len() > 100 {
            return Err(Error::Invalid);
        }
        for entry in entries {
            let args = entry.iter().map(String::as_str).collect::<Vec<_>>();
            rows.push(bookmark(&args)?);
        }
    }
    if let Some(data) = read(TASKS, asana::MAX_BYTES)? {
        let tasks = asana::Snapshot::import(&data).map_err(|_| Error::Invalid)?;
        for task in tasks.find("") {
            rows.push(records::local("asana", &task.name, asana::TITLE, None));
        }
    }
    Ok(rows)
}

fn bookmark(args: &[&str]) -> Result<Row> {
    let (display, action) = match *args {
        ["calendly"] => calendly::shortcut(),
        ["canva"] => canva::shortcut(),
        ["strava"] => strava::shortcut(),
        ["todoist"] => {
            let (display, today) = todoist::shortcut();
            return Ok(records::local(
                "todoist",
                &display.title,
                &display.detail,
                Some(today.uri().into()),
            ));
        }
        ["jira", site, key] => jira_cloud::shortcut(site, key).ok_or(Error::Invalid)?,
        ["clickup", workspace, space] => {
            clickup::shortcut(workspace, space).ok_or(Error::Invalid)?
        }
        ["monday", account, link] => {
            let view = monday_com::BoardView::parse(account, link)?;
            (view.present(), view.act())
        }
        ["notion-page", title, id] => notion::shortcut(notion::Kind::Page, title, id)?,
        ["notion-database", title, id] => notion::shortcut(notion::Kind::Database, title, id)?,
        ["confluence", site, key, id, title] => {
            let space = confluence_cloud::Space { site, key };
            let page = confluence_cloud::Bookmark {
                space,
                page_id: id.parse().map_err(|_| Error::Invalid)?,
                title,
            };
            confluence_cloud::shortcut(space, &page, "").ok_or(Error::Invalid)?
        }
        ["box-file", id, label] => r#box::shortcut(r#box::Target::File(id), label)?,
        ["box-folder", id, label] => r#box::shortcut(r#box::Target::Folder(id), label)?,
        ["coda", doc_id, title] => coda::shortcut(coda::Target::Document { doc_id }, title)?,
        ["coda", doc_id, segment, title] => {
            coda::shortcut(coda::Target::Page { doc_id, segment }, title)?
        }
        ["evernote", notebook, title, link] => {
            let note = evernote::Shortcut::new(notebook, title, link).ok_or(Error::Invalid)?;
            (
                Display {
                    title: note.title().into(),
                    detail: format!("Evernote · {notebook}"),
                },
                Action::Open(note.target().into()),
            )
        }
        ["nextcloud", host] => nextcloud::shortcut(host).ok_or(Error::Invalid)?,
        ["bitbucket", repo] => bitbucket_cloud::shortcut(repo).ok_or(Error::Invalid)?,
        ["netlify", project] => netlify::shortcut(project.try_into()?),
        ["vercel", project, branch, scope, preview] => {
            vercel::shortcut(project, branch, scope, preview).ok_or(Error::Invalid)?
        }
        ["datadog", site, "dashboards"] => {
            datadog::shortcut(site, datadog::View::Dashboards).ok_or(Error::Invalid)?
        }
        ["datadog", site, "monitors"] => {
            datadog::shortcut(site, datadog::View::TriggeredMonitors).ok_or(Error::Invalid)?
        }
        ["grafana", origin, org, link] => {
            let instance =
                grafana::ApprovedInstance::new(origin, org.parse().map_err(|_| Error::Invalid)?)?;
            grafana::shortcut(&instance, link)?
        }
        ["figma", key, label] => figma::shortcut(figma::File::Design(key), label)?,
        ["figjam", key, label] => figma::shortcut(figma::File::FigJam(key), label)?,
        ["miro", title, board] => miro::shortcut(title, board)?,
        ["zendesk", site, ticket] => zendesk::shortcut(site, ticket)?,
        ["intercom", workspace, id] => intercom::shortcut(workspace, id).ok_or(Error::Invalid)?,
        ["freshdesk", site, ticket] => freshdesk::shortcut(site, ticket).ok_or(Error::Invalid)?,
        ["webex", account, site, ref events @ ..] => {
            let events = events
                .chunks(3)
                .map(|event| {
                    let [account, time, meeting_url] = *event else {
                        return Err(Error::Invalid);
                    };
                    Ok(webex::Occurrence {
                        account,
                        start_unix: time.parse().map_err(|_| Error::Invalid)?,
                        meeting_url,
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            let Some(next) =
                webex::next_meeting(account, site, jiff::Timestamp::now().as_second(), &events)
            else {
                return Ok(row("No upcoming Webex meeting", site, "Back", Manage));
            };
            (
                Display {
                    title: "Next Webex meeting".into(),
                    detail: format!("{account} · {site}"),
                },
                Action::Open(next.destination().into()),
            )
        }
        _ => return Err(Error::Invalid),
    };
    let Action::Open(link) = action else {
        return Err(Error::Denied);
    };
    let url = Url::parse(&link).map_err(|_| Error::Invalid)?;
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return Err(Error::Denied);
    }
    let host = url.host_str().ok_or(Error::Invalid)?;
    Ok(records::local(
        args[0],
        &display.title,
        &format!("{host} · {}", display.detail),
        Some(link),
    ))
}

#[test]
fn only_typed_local_actions_reach_private_rows() {
    for args in [
        &["https://example.org"][..],
        &["jira", "site/other", "ABC-1"],
        &["todoist", "other"],
        &["nextcloud", "a.example@evil.example"],
    ] {
        assert!(bookmark(args).is_err());
    }
    let local = bookmark(&["todoist"]).unwrap();
    assert_eq!(local.action, "Open in app");
    assert!(
        matches!(&local.intent.0, Command::Record(r, _) if r.target() == Some("todoist://today"))
    );
    assert!(
        !local
            .alternatives
            .iter()
            .any(|(name, _)| *name == "Copy link")
    );
    let web = bookmark(&["jira", "example", "ABC-1"]).unwrap();
    assert_eq!(web.action, "Open in app");
    assert!(matches!(&web.intent.0, Command::Record(r, _)
        if r.target() == Some("https://example.atlassian.net/browse/ABC-1")));
    assert!(
        web.alternatives
            .iter()
            .any(|(name, _)| *name == "Copy link")
    );
}
