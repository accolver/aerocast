use super::*;
use cast_core::QueryTicket;
use cast_plugins_builtin::{ConnectedEvents, LauncherCalendar};
use std::time::Duration;

#[derive(Default)]
pub(super) struct Lane {
    worker: Option<search::Lane>,
    calendar: Option<Arc<LauncherCalendar>>,
    revision: u64,
    connected: Arc<ConnectedEvents>,
    fetched: Option<Instant>,
    loading: bool,
    active: Option<QueryTicket>,
    next: Option<Instant>,
    serial: Arc<AtomicU64>,
}

impl Lane {
    pub(super) fn clear(&mut self) {
        self.serial.fetch_add(1, Ordering::AcqRel);
        *self = Self::default();
    }
}

impl BrainHost {
    pub(crate) fn calendar_tick(&mut self) -> Option<Duration> {
        let next = self.workers.agenda.next?;
        if Instant::now() >= next {
            self.workers.agenda.active = None;
            self.sync_calendar();
        }
        self.workers
            .agenda
            .next
            .map(|t| t.saturating_duration_since(Instant::now()))
    }

    pub(super) fn sync_calendar(&mut self) {
        let revision = self.workers.revision.load(Ordering::Acquire);
        if self.workers.agenda.revision != revision {
            self.workers.agenda.clear();
            self.workers.agenda.revision = revision;
        }
        let target = self
            .state
            .active_root_query()
            .filter(|(_, q)| {
                !self.state.is_scoped_root_query()
                    && !self
                        .state
                        .config()
                        .plugin_overrides
                        .get("builtin.calendar")
                        .and_then(|p| p.preferences.get("launcher"))
                        .is_some_and(|v| v == "false")
                    && !q.trim().starts_with(['/', '~'])
            })
            .map(|(ticket, query)| (ticket, query, true))
            .or_else(|| {
                self.state
                    .active_search()
                    .and_then(|(ticket, owner, query)| {
                        (owner.as_str() == "builtin.calendar").then_some((ticket, query, false))
                    })
            });
        let Some((ticket, query, root)) = target.filter(|_| {
            self.state
                .plugins()
                .is_active(&PluginId::new("builtin.calendar"))
                && !self
                    .state
                    .config()
                    .search
                    .disabled_commands
                    .contains("builtin.calendar:search")
                && self.state.lock_epoch() % 2 == 0
        }) else {
            let lane = &mut self.workers.agenda;
            lane.active = None;
            lane.next = None;
            lane.serial.fetch_add(1, Ordering::AcqRel);
            return;
        };
        if self.workers.agenda.active == Some(ticket) {
            return;
        }
        let invalid = self.cancellation();
        let lane = &mut self.workers.agenda;
        lane.active = Some(ticket);
        lane.next = root.then(|| Instant::now() + Duration::from_secs(30));
        if !lane.loading
            && lane
                .fetched
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(60))
            && self.sender.monitored.load(Ordering::Acquire)
            && self
                .state
                .plugins()
                .is_active(&PluginId::new(cast_plugins_builtin::connections::ID))
            && calendar_available()
        {
            lane.loading = self.workers.connections.load_agenda(
                self.sender.clone(),
                self.state.lock_epoch(),
                invalid,
                |brain, events| {
                    let lane = &mut brain.workers.agenda;
                    lane.connected = Arc::new(events);
                    lane.fetched = Some(Instant::now());
                    lane.loading = false;
                    lane.active = None;
                    brain.sync_calendar();
                },
            );
        }
        if lane.loading && !root {
            return;
        }
        let calendar = lane
            .calendar
            .get_or_insert_with(|| {
                Arc::new(LauncherCalendar::new(
                    self.state.config(),
                    self.backend.clone(),
                ))
            })
            .clone();
        let connected = lane.connected.clone();
        let query = Zeroizing::new(query.to_owned());
        let serial = lane.serial.clone();
        let seq = serial.fetch_add(1, Ordering::AcqRel) + 1;
        let worker = lane.worker.get_or_insert_with(search::Lane::new);
        let sender = self.sender.clone();
        let epoch = self.state.lock_epoch();
        let had_rows = self.state.has_root_calendar();
        worker.replace(Some(Box::new(move || {
            let cancelled = || serial.load(Ordering::Acquire) != seq || sender.epoch() != epoch;
            if cancelled() {
                return;
            }
            let rows = calendar.search(&query, root, &connected, &cancelled);
            // A launcher with no calendar matches needs no extra UI update.
            if cancelled() || (root && !had_rows && !rows.as_ref().is_ok_and(|r| !r.is_empty())) {
                return;
            }
            let _ = sender.tx.send(Box::new(move |brain| {
                if serial.load(Ordering::Acquire) != seq || brain.sender.epoch() != epoch {
                    return;
                }
                let changed = if root {
                    brain
                        .state
                        .set_root_calendar(ticket, rows.unwrap_or_default())
                } else {
                    brain.state.finish_search(ticket, rows)
                };
                if changed {
                    brain.publish_snapshot();
                }
            }));
        })));
    }
}

fn calendar_available() -> bool {
    static AVAILABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        cast_connections::available()
            .iter()
            .any(|d| matches!(d.id, "google.calendar" | "microsoft.calendar"))
    })
}

#[cfg(test)]
#[test]
fn calendar_connected_meeting_reaches_home_and_schedule_and_clears_on_lock() {
    use cast_protocol::ViewNode;
    use jiff::{ToSpan, Zoned};
    let backend: Arc<dyn PlatformBackend> = Arc::new(cast_platform::MockPlatformBackend::default());
    let config = AeroCastConfig::parse_for_profile(
        "[calendar]\neventkit='off'\n[plugins.'builtin.calendar'.preferences]\ndisable-local='true'",
        OsProfile::Macos,
    ).unwrap();
    let (mut state, plugins) = index_catalog(
        config,
        &backend,
        vec![],
        &HashMap::new(),
        CatalogLoad::Startup,
    )
    .unwrap();
    state.show(None, SimInstant(1), SimWallTime(1000));
    let (sender, updates) = BrainSender::channel(0);
    let store = Arc::new(Mutex::new(None));
    let mut brain = BrainHost {
        mailbox: UiMailbox::new(state.snapshot(), |_| {}),
        workers: Workers::new(&sender, store.clone()),
        sender,
        state,
        backend,
        plugins,
        store,
        boot_instant: Instant::now(),
    };
    let mut events = ConnectedEvents::default();
    let now = Zoned::now();
    for (name, mins) in [("Design sync", 5i64), ("Budget planning", 45)] {
        events.add(
            name.into(),
            (
                now.checked_add(mins.minutes()).unwrap(),
                now.checked_add((mins + 30).minutes()).unwrap(),
            ),
            false,
            String::new(),
            String::new(),
            vec!["https://meet.google.com/abc-defg-hij".into()],
        );
    }
    brain.workers.agenda.connected = Arc::new(events);
    brain.workers.agenda.fetched = Some(Instant::now());
    let wait_for = |brain: &mut BrainHost, title: &str| {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let snap = brain.state.snapshot();
            if let Some(ViewNode::List {
                frame_id, sections, ..
            }) = snap.active_view
                && sections
                    .iter()
                    .flat_map(|s| &s.items)
                    .any(|i| i.title == title)
            {
                return (snap.session_id.unwrap(), frame_id, sections);
            }
            updates
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap()(brain);
        }
    };
    brain.publish_snapshot();
    let (session_id, frame_id, sections) = wait_for(&mut brain, "Design sync");
    assert_eq!(sections[0].items[0].title, "Design sync");
    assert_eq!(sections[0].items[0].actions[0].id.0, "join");
    brain.handle_intent(UiIntent::QueryChanged {
        session_id,
        frame_id,
        query: "budget".into(),
    });
    wait_for(&mut brain, "Budget planning");
    brain.state.push_search_view(
        PluginId::new("builtin.calendar"),
        "Search events".into(),
        true,
    );
    brain.publish_snapshot();
    let (_, _, sections) = wait_for(&mut brain, "Design sync");
    assert_eq!(sections[0].items.len(), 2);
    let weak = Arc::downgrade(&brain.workers.agenda.connected);
    brain.change_lock(true);
    assert!(brain.state.is_locked());
    assert!(weak.upgrade().is_none());
}
