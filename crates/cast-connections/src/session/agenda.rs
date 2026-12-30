use super::*;

fn read<C: Connector>(
    connector: C,
    client: &mut dyn Client,
    resource: &str,
    project: impl Fn(C::Record) -> Option<Occurrence>,
) -> Result<Vec<Occurrence>> {
    let mut events = vec![];
    let mut cursor = None;
    let now = jiff::Timestamp::now().as_second();
    for _ in 0..10 {
        client.check()?;
        let bounds = Bounds {
            now,
            remaining: 50 - events.len(),
        };
        let page = connector.fetch(client, resource, bounds, cursor.as_deref())?;
        events.extend(page.items.into_iter().filter_map(&project));
        cursor = page.next;
        if cursor.is_none() || events.len() >= 50 {
            break;
        }
    }
    Ok(events)
}

impl Session {
    /// Called on the same serial lane as selection, disconnect and token rotation.
    pub fn agenda(
        &mut self,
        db: &mut Store,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Option<Vec<Occurrence>>> {
        self.read_agenda(db, cancelled, &mut Direct::new()?, enabled)
    }

    fn read_agenda(
        &mut self,
        db: &mut Store,
        cancelled: &dyn Fn() -> bool,
        http: &mut dyn Transport,
        available: fn(&str) -> bool,
    ) -> Result<Option<Vec<Occurrence>>> {
        let Some(bytes) = db.connection_vault().map_err(|_| Error::Locked)? else {
            return Ok(None);
        };
        let grants = serde_json::from_slice(&bytes).map_err(|_| Error::Locked)?;
        let mut work = Work {
            previous: Some(bytes),
            grants,
            db,
            cancelled,
            http,
        };
        let mut events = None;
        let mut failure = None;
        for id in work.grants.iter().map(|g| g.id.clone()).collect::<Vec<_>>() {
            let mut g = work.grant(&id)?.clone();
            if !available(&g.feature) || g.selected.is_empty() {
                continue;
            }
            let spec = match g.feature.as_str() {
                "google.calendar" => connector_google_calendar::agenda_spec(),
                "microsoft.calendar" => connector_outlook_calendar::connector().definition(),
                _ => continue,
            };
            validate(spec)?;
            if !g.matches(&provider(spec.provider)?, spec) {
                failure = Some(Error::Reconnect);
                continue;
            }
            for resource in g.selected.clone() {
                work.check()?;
                let result =
                    self.scoped(&mut work, spec, &mut g, Some(&resource), false, |client| {
                        if spec.id == "google.calendar" {
                            read(
                                connector_google_calendar::connector(),
                                client,
                                &resource,
                                |r| r.occurrence(),
                            )
                        } else {
                            read(
                                connector_outlook_calendar::connector(),
                                client,
                                &resource,
                                |r| r.occurrence(),
                            )
                        }
                    });
                match result {
                    Ok(batch) => events.get_or_insert_with(Vec::new).extend(batch),
                    Err(e @ (Error::Cancelled | Error::Locked)) => return Err(e),
                    Err(e) => {
                        failure = Some(e);
                        if matches!(e, Error::Reconnect | Error::Limited) {
                            break;
                        }
                    }
                }
            }
        }
        work.check()?;
        if events.is_none()
            && let Some(e) = failure
        {
            return Err(e);
        }
        Ok(events)
    }
}

#[cfg(test)]
#[test]
fn calendar_saved_grant_refreshes_and_reads_only_the_selection() {
    use serde_json::{Value, json};
    struct Api;
    impl Transport for Api {
        fn send(&mut self, url: Url, request: Request<'_>) -> Result<Value> {
            let d = connector_google_calendar::agenda_spec();
            match request {
                Request::InsertEvent(..) => panic!("Agenda reads must never create events"),
                Request::Form(_) => Ok(json!({"access_token":"bearer", "token_type":"Bearer",
                    "scope":d.scopes.join(" "), "expires_in":3600})),
                Request::Get(_) if url.host_str() == Some("openidconnect.googleapis.com") => {
                    Ok(json!({"sub":"one","email_verified":true,"email":"one@example.invalid"}))
                }
                Request::Get(token) => {
                    assert_eq!(token, "bearer");
                    assert_eq!(url.path(), "/calendar/v3/calendars/work/events");
                    assert!(
                        url.query_pairs()
                            .any(|(k, v)| k == "fields" && v.contains("conferenceData"))
                    );
                    let start = jiff::Timestamp::now().as_second() + 60;
                    let at = |s| jiff::Timestamp::from_second(s).unwrap().to_string();
                    Ok(json!({"items":[{"summary":"Standup","status":"confirmed",
                        "start":{"dateTime":at(start)}, "end":{"dateTime":at(start+600)},
                        "hangoutLink":"https://meet.google.com/abc-defg-hij"}]}))
                }
            }
        }
    }
    let mut db = super::tests::db();
    let spec = connector_google_calendar::agenda_spec();
    let grant = json!({"account":"account", "id":"grant", "issuer":"https://accounts.google.com",
        "subject":"one", "label":"Work", "client":"offline-public-id", "audience":"googleapis",
        "scopes":spec.scopes, "refresh":"refresh", "feature":spec.id, "version":1,
        "selected":["work"], "revision":1, "reconnect":false});
    db.save_connection_vault(None, &serde_json::to_vec(&[grant]).unwrap())
        .unwrap();
    let mut session = Session::default();
    let events = session
        .read_agenda(&mut db, &|| false, &mut Api, |_| true)
        .unwrap()
        .unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].video, ["https://meet.google.com/abc-defg-hij"]);
    assert!(
        session
            .read_agenda(&mut db, &|| false, &mut Api, |_| false)
            .unwrap()
            .is_none()
    );
}
