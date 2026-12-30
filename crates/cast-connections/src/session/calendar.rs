use super::*;
use jiff::{Timestamp, ToSpan, civil::Date};
use serde_json::json;

// Read-only grants remain valid. Only explicit re-consent can persist version 2.
fn with_write_access(mut d: Definition) -> Definition {
    d.version = 2;
    d.scopes = &[
        "https://www.googleapis.com/auth/calendar.calendarlist.readonly",
        "https://www.googleapis.com/auth/calendar.events",
    ];
    d.permission = "Google allows reading, editing and deleting events across calendars. AeroCast creates events only on selected calendars and sends invitations to attendees.";
    d
}

pub(super) fn write_spec(d: Definition) -> Result<Definition> {
    if d.id != "google.calendar" {
        return Err(Error::Denied);
    }
    let d = with_write_access(d);
    validate(d)?;
    Ok(d)
}

impl Grant {
    pub(super) fn consent_spec(&self, d: Definition) -> Definition {
        if d.id == "google.calendar" && self.version == 2 {
            with_write_access(d)
        } else {
            d
        }
    }

    pub(super) fn destinations(&self) -> impl Iterator<Item = (String, &str, String)> {
        self.writable
            .iter()
            .enumerate()
            .filter(|(_, (id, _))| self.selected.contains(id))
            .map(|(index, (id, name))| {
                (
                    format!("connected:{}:{}:{index}", self.id, self.revision),
                    id.as_str(),
                    format!("Google · {} · {}", clean(&self.label), name),
                )
            })
    }
}

pub fn calendar_destinations(db: &mut Store) -> Result<Vec<(String, String)>> {
    let d = write_spec(connector_google_calendar::connector().definition())?;
    let p = provider(d.provider)?;
    if !enabled(d.id) || p.registration().is_err() {
        return Ok(vec![]);
    }
    let Some(bytes) = db.connection_vault().map_err(|_| Error::Locked)? else {
        return Ok(vec![]);
    };
    let grants: Vec<Grant> = serde_json::from_slice(&bytes).map_err(|_| Error::Locked)?;
    Ok(grants
        .iter()
        .filter(|g| g.matches(&p, d))
        .flat_map(Grant::destinations)
        .map(|(key, _, label)| (key, label))
        .collect())
}

#[derive(Clone)]
pub struct CalendarEvent {
    pub title: String,
    pub date: Date,
    pub start: Option<Timestamp>,
    pub minutes: i64,
    pub location: String,
    pub notes: String,
    pub attendees: Vec<String>,
}

impl Intent {
    pub fn create_event(target: String, event: CalendarEvent) -> Self {
        Self(Insert(target, event))
    }
}

impl Session {
    pub(super) fn insert_calendar_event(
        &mut self,
        w: &mut Work<'_>,
        d: Definition,
        target: &str,
        event: CalendarEvent,
    ) -> Result<()> {
        let p = provider(d.provider)?;
        let (mut g, id) = w
            .grants
            .iter()
            .filter(|g| g.matches(&p, d))
            .find_map(|g| {
                g.destinations()
                    .find(|(key, _, _)| key == target)
                    .map(|(_, id, _)| (g.clone(), id.to_owned()))
            })
            .ok_or(Error::Denied)?;
        let mut url = Url::parse("https://www.googleapis.com/calendar/v3/calendars")
            .map_err(|_| Error::Invalid)?;
        url.path_segments_mut()
            .map_err(|_| Error::Invalid)?
            .push(&id)
            .push("events");
        url.query_pairs_mut().append_pair("fields", "id");
        let (start, end) = if let Some(start) = event.start {
            let end = start
                .checked_add(event.minutes.minutes())
                .map_err(|_| Error::Invalid)?;
            (
                json!({"dateTime":start.to_string()}),
                json!({"dateTime":end.to_string()}),
            )
        } else {
            let end = event
                .date
                .checked_add(1.day())
                .map_err(|_| Error::Invalid)?;
            (
                json!({"date":event.date.to_string()}),
                json!({"date":end.to_string()}),
            )
        };
        let mut body = json!({"summary":event.title, "location":event.location,
            "description":event.notes, "start":start, "end":end});
        if !event.attendees.is_empty() {
            url.query_pairs_mut().append_pair("sendUpdates", "all");
            body["attendees"] = event
                .attendees
                .iter()
                .map(|email| json!({"email":email}))
                .collect();
        }
        self.authorized(w, d, &mut g, Some(&id), false, |send| {
            let response = send(url, Some(&body))?;
            if !response["id"].as_str().is_some_and(|id| !id.is_empty()) {
                return Err(Error::Invalid);
            }
            Ok(())
        })?;
        self.cache.remove(&g.id);
        Ok(())
    }
}
