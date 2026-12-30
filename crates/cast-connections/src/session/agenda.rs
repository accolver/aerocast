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
    ) -> Result<Vec<Occurrence>> {
        let Some(bytes) = db.connection_vault().map_err(|_| Error::Locked)? else {
            return Ok(vec![]);
        };
        let grants = serde_json::from_slice(&bytes).map_err(|_| Error::Locked)?;
        let mut http = Direct::new()?;
        let mut work = Work {
            previous: Some(bytes),
            grants,
            db,
            cancelled,
            http: &mut http,
        };
        let mut events = vec![];
        for id in work.grants.iter().map(|g| g.id.clone()).collect::<Vec<_>>() {
            let mut g = work.grant(&id)?.clone();
            if g.reconnect || !enabled(&g.feature) {
                continue;
            }
            let spec = match g.feature.as_str() {
                "google.calendar" => connector_google_calendar::agenda_spec(),
                "microsoft.calendar" => connector_outlook_calendar::connector().definition(),
                _ => continue,
            };
            validate(spec)?;
            provider(spec.provider)?.registration()?;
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
                    Ok(batch) => events.extend(batch),
                    Err(e @ (Error::Cancelled | Error::Locked)) => return Err(e),
                    Err(Error::Reconnect | Error::Limited) => break,
                    Err(_) => continue,
                }
            }
        }
        work.check()?;
        Ok(events)
    }
}
