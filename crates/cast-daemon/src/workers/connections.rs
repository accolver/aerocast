//! Single writer for grants, rotation and resource selection. Never borrow the
//! catalog or the shared database while waiting on a browser or provider.
use super::*;
use cast_connections::{Error, Intent, Row, Session};
use cast_core::{PrivateRow, QueryTicket};
use cast_plugins_builtin::connections::{ID, PRIVATE_ACTION_SLOTS as ACTION_SLOTS, private_action};
use cast_protocol::{IconSpec, ItemId, ListItem, StableCommandKey};

const PENDING_ERROR_TTL: std::time::Duration = std::time::Duration::from_secs(300);

#[derive(Default)]
pub(super) struct Lane {
    session: Arc<Mutex<Option<Session>>>,
    queue: Option<SyncSender<Job>>,
    generation: Arc<AtomicU64>,
    intents: HashMap<String, Vec<Intent>>,
    active: Option<QueryTicket>,
    pending_error: Option<(u64, Instant, Error)>,
    /// Opaque row keys from the last display, reused only when a quick
    /// (in-place) edit re-renders the same picker so the cursor stays put.
    prev_keys: Vec<String>,
    reuse_keys: bool,
}

impl Lane {
    pub(super) fn queue(&mut self) -> &SyncSender<Job> {
        self.queue.get_or_insert_with(|| bounded_lane(2))
    }

    pub(super) fn calendar_writer(
        &self,
    ) -> impl FnOnce(
        &BrainSender,
        &std::collections::BTreeMap<String, String>,
        &dyn Fn() -> bool,
    ) -> PluginActionOutcome
    + Send
    + 'static {
        let session = self.session.clone();
        let generation = self.generation.clone();
        let seq = generation.load(Ordering::Acquire);
        move |sender, values, cancelled| {
            let cancelled = || {
                cancelled()
                    || !sender.monitored.load(Ordering::Acquire)
                    || generation.load(Ordering::Acquire) != seq
            };
            let form = match cast_plugins_builtin::validate_event_form(values) {
                Ok(form) => form,
                Err(errors) => return PluginActionOutcome::FormValidationErrors(errors),
            };
            let start = match form.start(jiff::tz::TimeZone::system()) {
                Ok(start) => start,
                Err(e) => return PluginActionOutcome::Error(e),
            };
            let intent = Intent::create_event(
                values["destination"].clone(),
                cast_connections::CalendarEvent {
                    title: form.title.into(),
                    date: form.date,
                    start,
                    minutes: form.duration_mins,
                    location: form.location.into(),
                    notes: form.notes.into(),
                    attendees: form.attendees.into_iter().map(str::to_owned).collect(),
                },
            );
            let mut current = session.lock().unwrap().take().unwrap_or_default();
            let result = connection_store(sender).and_then(|mut db| {
                current.run(&mut db, intent, &cancelled, &|_| Err(Error::Denied))
            });
            {
                let mut slot = session.lock().unwrap();
                if !cancelled() && !matches!(result, Err(Error::Locked)) {
                    *slot = Some(current);
                }
            }
            match result {
                Ok(_) => PluginActionOutcome::Done {
                    hide_overlay: false,
                    hud: Some("Event created in Google Calendar".into()),
                    toast: None,
                },
                Err(Error::Offline | Error::Invalid) => PluginActionOutcome::Error(
                    "Couldn’t confirm creation. Check Google Calendar before retrying.".into(),
                ),
                Err(e) => PluginActionOutcome::Error(message(e).into()),
            }
        }
    }

    pub(super) fn load_agenda(
        &mut self,
        sender: BrainSender,
        epoch: u64,
        invalid: impl Fn() -> bool + Send + 'static,
        done: impl FnOnce(&mut BrainHost, cast_plugins_builtin::ConnectedEvents) + Send + 'static,
    ) -> bool {
        let session = self.session.clone();
        let generation = self.generation.clone();
        let seq = generation.load(Ordering::Acquire);
        let queue = self.queue();
        queue.try_send(Box::new(move || {
            let cancelled = || {
                invalid() || generation.load(Ordering::Acquire) != seq
                    || !sender.monitored.load(Ordering::Acquire)
            };
            if cancelled() {
                return;
            }
            let mut current = session.lock().unwrap().take().unwrap_or_default();
            let result = (|| {
                #[cfg(not(test))]
                let mut store = Store::open(&store_path()).map_err(|_| Error::Locked)?;
                #[cfg(test)]
                let mut store = Store::memory().map_err(|_| Error::Locked)?;
                history::unlock_secrets(&mut store, epoch, &sender).map_err(|_| Error::Locked)?;
                current.agenda(&mut store, &cancelled)
            })();
            {
                let mut slot = session.lock().unwrap();
                if cancelled() {
                    return;
                }
                if !matches!(result, Err(Error::Locked)) {
                    *slot = Some(current);
                }
            }
            let mut events = match &result {
                Ok(None) => cast_plugins_builtin::ConnectedEvents::default(),
                Ok(Some(_)) => cast_plugins_builtin::ConnectedEvents::selected(None),
                Err(e) => cast_plugins_builtin::ConnectedEvents::selected(Some(message(*e))),
            };
            for event in result.ok().flatten().unwrap_or_default() {
                events.add_with_app(
                    event.title,
                    (event.start, event.end),
                    event.all_day,
                    event.location,
                    event.description,
                    event.video,
                    event.open_url,
                    event.source_app,
                );
            }
            let _ = sender.tx.send(Box::new(move |brain| {
                if !invalid() && generation.load(Ordering::Acquire) == seq
                    && brain.sender.monitored.load(Ordering::Acquire) {
                    done(brain, events);
                }
            }));
        })).is_ok()
    }

    pub(super) fn purge(&mut self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        self.intents.clear();
        self.prev_keys.clear();
        self.reuse_keys = false;
        self.active = None;
        self.pending_error = None;
        // A busy worker drops its local session when it observes cancellation.
        self.session.lock().unwrap().take();
    }
    /// Validate before retiring the entire row, so a forged slot or busy
    /// picker cannot consume valid siblings.
    fn take_action(&mut self, key: &str, action: &str) -> Option<(Intent, Vec<Intent>)> {
        let slot = ACTION_SLOTS.iter().position(|&id| id == action)?;
        let intent = self.intents.get(key)?.get(slot)?;
        if self.active.is_some() && !intent.is_cancel() {
            return None;
        }
        Some((intent.clone(), self.intents.remove(key)?))
    }

    fn display(&mut self, rows: Vec<Row>) -> Vec<PrivateRow> {
        self.intents.clear();
        let prev = std::mem::take(&mut self.prev_keys);
        let reuse = std::mem::take(&mut self.reuse_keys) && prev.len() == rows.len();
        let mut out = Vec::with_capacity(rows.len());
        for (i, r) in rows.into_iter().enumerate() {
            let key = if reuse {
                prev[i].clone()
            } else {
                let mut bytes = [0; 16];
                if getrandom::fill(&mut bytes).is_err() {
                    continue;
                }
                format!("row-{:032x}", u128::from_le_bytes(bytes))
            };
            self.prev_keys.push(key.clone());
            let mut intents = Vec::new();
            let mut actions = Vec::new();
            for (slot, (title, intent)) in ACTION_SLOTS
                .into_iter()
                .zip(std::iter::once((r.action, r.intent)).chain(r.alternatives))
            {
                intents.push(intent);
                actions.push(private_action(slot, title));
            }
            self.intents.insert(key.clone(), intents);
            // Include the section (account) so local filtering can match it.
            let preview = match &r.group {
                Some(g) => format!("{}\n\n{}\n\n{g}", r.title, r.detail),
                None => format!("{}\n\n{}", r.title, r.detail),
            };
            out.push(PrivateRow {
                group: r.group,
                image_request: None,
                image_detail: None,
                image_bytes: None,
                characters: 0,
                words: 0,
                pinned: false,
                checked: r.checked,
                preview: Zeroizing::new(preview),
                item: ListItem {
                    stable_key: StableCommandKey::new(ID, &key),
                    id: ItemId(key),
                    title: r.title,
                    subtitle: Some(r.detail),
                    icon: IconSpec::Symbol(r.icon.into()),
                    accessories: r
                        .badge
                        .map(|text| cast_protocol::Accessory { text, tag: true })
                        .into_iter()
                        .collect(),
                    actions,
                },
            });
        }
        out
    }
}
fn connection_store(sender: &BrainSender) -> Result<Store, Error> {
    if !sender.monitored.load(Ordering::Acquire) {
        return Err(Error::Locked);
    }
    let epoch = sender.epoch();
    #[cfg(not(test))]
    let mut store = Store::open(&store_path()).map_err(|_| Error::Locked)?;
    #[cfg(test)]
    let mut store = Store::memory().map_err(|_| Error::Locked)?;
    history::unlock_secrets(&mut store, epoch, sender).map_err(|_| Error::Locked)?;
    Ok(store)
}

pub(super) fn add_calendars(sender: &BrainSender, outcome: &mut PluginActionOutcome) {
    use cast_protocol::FormFieldKind;
    if let PluginActionOutcome::PushForm { fields, .. } = outcome
        && let Some(field) = fields.iter_mut().find(|f| f.id == "destination")
        && let FormFieldKind::Dropdown { options } = &mut field.kind
        && cast_connections::available()
            .iter()
            .any(|d| d.id == "google.calendar")
        && let Ok(mut store) = connection_store(sender)
        && let Ok(destinations) = cast_connections::calendar_destinations(&mut store)
    {
        options.splice(1..1, destinations);
    }
}
fn message(e: Error) -> &'static str {
    match e {
        Error::Cancelled => "Setup cancelled or expired",
        Error::Locked => "Unlock your system keychain and try again",
        Error::Denied => "Access denied · Review permissions or administrator policy",
        Error::Offline => "Provider unavailable · Check your connection",
        Error::Limited => "Provider limit reached · Try again later",
        Error::Reconnect => "Authorization expired · Reconnect this account",
        Error::Invalid => "Could not verify the provider response",
        Error::Unsupported => "Unavailable in this build",
    }
}
fn error_row(e: Error) -> Row {
    Row {
        icon: "info",
        ..Row::new(
            message(e),
            "Press Enter to go back to Manage Connections.",
            "Back",
            Intent::manage(),
        )
    }
}

#[test]
fn private_launcher_activation_filters_locally_and_rejects_late_completion() {
    use cast_platform::MockPlatformBackend;
    use cast_protocol::ViewNode;
    let (sender, updates) = BrainSender::channel(0);
    sender.simulate_awake();
    let backend: Arc<dyn PlatformBackend> = Arc::new(MockPlatformBackend::default());
    let (mut state, plugins) = index_catalog(
        AeroCastConfig::default_for_profile(OsProfile::LinuxX11),
        &backend,
        vec![],
        &HashMap::new(),
        CatalogLoad::Startup,
    )
    .unwrap();
    state.show(None, SimInstant(0), SimWallTime(0));
    let mailbox = UiMailbox::new(state.snapshot(), |_| {});
    let store = Arc::new(Mutex::new(None));
    let mut brain = BrainHost {
        state,
        plugins,
        mailbox,
        backend,
        boot_instant: Instant::now(),
        workers: Workers::new(&sender, store.clone()),
        store,
        sender,
    };
    let snap = brain.state.snapshot();
    let session_id = snap.session_id.unwrap();
    let Some(ViewNode::List { frame_id, .. }) = snap.active_view else {
        panic!()
    };
    brain.handle_intent(UiIntent::QueryChanged {
        session_id,
        frame_id,
        query: "manage connections".into(),
    });
    let Some(ViewNode::List { sections, .. }) = brain.state.snapshot().active_view else {
        panic!()
    };
    let cmd = sections
        .iter()
        .flat_map(|s| &s.items)
        .find(|r| r.stable_key.as_str() == "builtin.connections:manage")
        .unwrap();
    brain.handle_intent(UiIntent::Activate {
        session_id,
        frame_id,
        target_item_id: cmd.id.clone(),
        action_id: cmd.actions[0].id.clone(),
    });
    assert_eq!(brain.state.private_owner(), Some(PluginId::new(ID)));
    let Some(ViewNode::List {
        frame_id,
        detail_pane: Some(detail),
        filter,
        ..
    }) = brain.state.snapshot().active_view
    else {
        panic!()
    };
    assert!(detail.plain_text && filter.is_none());
    brain.handle_intent(UiIntent::QueryChanged {
        session_id,
        frame_id,
        query: "private synthetic needle".into(),
    });
    assert!(brain.state.active_root_query().is_none() && brain.state.active_search().is_none());
    let completion = updates
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    brain.change_lock(true);
    completion(&mut brain);
    assert!(brain.state.private_owner().is_none());
    assert!(brain.workers.connections.intents.is_empty());
}

#[test]
fn private_action_slots_are_bounded_opaque_and_expire_on_redisplay() {
    let mut lane = Lane::default();
    let mut row = Row::new(
        "Private title",
        "Private account",
        "View details",
        Intent::manage(),
    );
    row.alternatives = vec![("Copy subject", Intent::feature("private".into())); 25];
    let first = lane.display(vec![row]);
    let item = &first[0].item;
    assert_eq!(item.actions.len(), ACTION_SLOTS.len());
    assert_eq!(lane.intents[&item.id.0].len(), ACTION_SLOTS.len());
    assert!(
        item.actions
            .iter()
            .map(|a| a.id.0.as_str())
            .eq(ACTION_SLOTS)
    );
    assert!(!item.id.0.contains("private"));
    assert!(lane.take_action(&item.id.0, "slot6").is_none());
    assert!(lane.take_action(&item.id.0, "slot5").is_some());
    assert!(lane.take_action(&item.id.0, "choose").is_none());
    lane.display(vec![Row::new("Other", "", "Open", Intent::manage())]);
    assert!(!lane.intents.contains_key(&item.id.0));
}

#[test]
fn checklist_rows_map_secondary_save_and_reuse_keys_only_for_quick_edits() {
    let rows = || {
        vec![
            Row {
                checked: Some(false),
                alternatives: vec![("Save", Intent::manage())],
                ..Row::new("Family", "", "Select", Intent::manage())
            },
            Row::new("Cancel setup", "", "Cancel", Intent::cancel()),
        ]
    };
    let mut lane = Lane::default();
    let first = lane.display(rows());
    assert_eq!(first[0].checked, Some(false));
    let actions: Vec<_> = first[0]
        .item
        .actions
        .iter()
        .map(|a| a.id.0.as_str())
        .collect();
    assert_eq!(actions, ["choose", "secondary"]);
    assert_eq!(
        first[0].item.actions[1].shortcut.as_deref(),
        Some("Mod+Enter")
    );
    assert_eq!(first[1].item.actions.len(), 1);
    assert_eq!(lane.intents[&first[0].item.id.0].len(), 2);
    let ids = |rows: &[PrivateRow]| rows.iter().map(|r| r.item.id.0.clone()).collect::<Vec<_>>();
    // A quick edit re-renders the same picker with the same opaque keys.
    lane.reuse_keys = true;
    let second = lane.display(rows());
    assert_eq!(ids(&first), ids(&second));
    // Any other display mints fresh keys.
    let third = lane.display(rows());
    assert_ne!(ids(&second), ids(&third));
    // A count mismatch never reuses keys, even for a quick edit.
    lane.reuse_keys = true;
    let fourth = lane.display(vec![Row::new("Working…", "", "Cancel", Intent::cancel())]);
    assert!(!ids(&third).contains(&fourth[0].item.id.0));
    lane.purge();
    assert!(lane.intents.is_empty() && lane.prev_keys.is_empty());
}

#[test]
fn in_flight_job_ignores_edits_but_allows_cancel() {
    use cast_platform::MockPlatformBackend;
    let (sender, _updates) = BrainSender::channel(0);
    sender.simulate_awake();
    let backend: Arc<dyn PlatformBackend> = Arc::new(MockPlatformBackend::default());
    let (mut state, plugins) = index_catalog(
        AeroCastConfig::default_for_profile(OsProfile::LinuxX11),
        &backend,
        vec![],
        &HashMap::new(),
        CatalogLoad::Startup,
    )
    .unwrap();
    state.show(None, SimInstant(0), SimWallTime(0));
    let mailbox = UiMailbox::new(state.snapshot(), |_| {});
    let store = Arc::new(Mutex::new(None));
    let mut brain = BrainHost {
        state,
        plugins,
        mailbox,
        backend,
        boot_instant: Instant::now(),
        workers: Workers::new(&sender, store.clone()),
        store,
        sender,
    };
    // Starts a job; the lane is now busy.
    brain.connection_action(StableCommandKey::new(ID, "manage"), "connections");
    assert!(brain.workers.connections.active.is_some());
    let before = brain.workers.connections.generation.load(Ordering::Acquire);
    // Pretend an edit row and its ⌘↵ Save are on screen.
    let lane = &mut brain.workers.connections;
    lane.intents
        .insert("row-edit".into(), vec![Intent::manage(), Intent::manage()]);
    brain.connection_action(StableCommandKey::new(ID, "row-edit"), "secondary");
    let lane = &brain.workers.connections;
    assert_eq!(
        lane.generation.load(Ordering::Acquire),
        before,
        "edit must not supersede"
    );
    assert!(
        lane.intents.contains_key("row-edit"),
        "ignored edit keeps row intents intact"
    );
    // Cancel is the one intent allowed to supersede the in-flight job.
    let cancel = brain
        .workers
        .connections
        .intents
        .iter()
        .find(|(_, intents)| intents[0].is_cancel())
        .map(|(k, _)| k.clone())
        .expect("working row offers cancel");
    brain.connection_action(StableCommandKey::new(ID, &cancel), "choose");
    assert!(brain.workers.connections.generation.load(Ordering::Acquire) > before);
}

#[test]
fn hidden_connection_error_surfaces_once_on_reopen_and_clears_on_lock() {
    use cast_platform::MockPlatformBackend;
    use cast_protocol::ViewNode;
    let (sender, _updates) = BrainSender::channel(0);
    sender.simulate_awake();
    let backend: Arc<dyn PlatformBackend> = Arc::new(MockPlatformBackend::default());
    let (mut state, plugins) = index_catalog(
        AeroCastConfig::default_for_profile(OsProfile::LinuxX11),
        &backend,
        vec![],
        &HashMap::new(),
        CatalogLoad::Startup,
    )
    .unwrap();
    state.show(None, SimInstant(0), SimWallTime(0));
    let mailbox = UiMailbox::new(state.snapshot(), |_| {});
    let store = Arc::new(Mutex::new(None));
    let mut brain = BrainHost {
        state,
        plugins,
        mailbox,
        backend,
        boot_instant: Instant::now(),
        workers: Workers::new(&sender, store.clone()),
        store,
        sender,
    };
    let owner = PluginId::new(ID);
    let epoch = brain.state.lock_epoch();

    // This test supplies its own completions. Take each job off the queue
    // without starting a real connection or racing the bounded worker.
    let (queue, jobs) = std::sync::mpsc::sync_channel(2);
    brain.workers.connections.queue = Some(queue);
    // Exercise the real hidden-completion handler: Denied is captured, Cancelled is ignored.
    brain.connection_action(StableCommandKey::new(ID, "manage"), "connections");
    drop(jobs.try_recv().unwrap());
    assert!(brain.workers.connections.active.is_some());
    let seq = brain.workers.connections.generation.load(Ordering::Acquire);
    brain.state.hide(true, brain.now_monotonic());
    brain.finish_connection_job(epoch, seq, owner.clone(), Err(Error::Cancelled), false);
    assert!(brain.workers.connections.pending_error.is_none());

    brain.state.show(None, SimInstant(2_000), SimWallTime(2));
    assert!(brain.state.is_visible());
    brain.connection_action(StableCommandKey::new(ID, "manage"), "connections");
    drop(jobs.try_recv().unwrap());
    assert!(brain.workers.connections.active.is_some());
    let seq = brain.workers.connections.generation.load(Ordering::Acquire);
    brain.state.hide(true, SimInstant(3_000));
    brain.finish_connection_job(epoch, seq, owner.clone(), Err(Error::Denied), false);
    assert!(matches!(
        brain.workers.connections.pending_error,
        Some((e_epoch, _, Error::Denied)) if e_epoch == epoch
    ));

    // Reopening Manage Connections surfaces the error once and consumes it.
    brain.state.show(None, SimInstant(4_000), SimWallTime(4));
    brain.connection_action(StableCommandKey::new(ID, "manage"), "connections");
    assert!(brain.workers.connections.pending_error.is_none());
    let Some(ViewNode::List { sections, .. }) = brain.state.snapshot().active_view else {
        panic!("expected private list view");
    };
    let titles: Vec<_> = sections
        .iter()
        .flat_map(|s| &s.items)
        .map(|i| i.title.as_str())
        .collect();
    assert_eq!(titles, vec![message(Error::Denied)]);

    // A second Manage Connections open dispatches normally instead of re-showing the error.
    brain.connection_action(StableCommandKey::new(ID, "manage"), "connections");
    drop(jobs.try_recv().unwrap());
    let Some(ViewNode::List { sections, .. }) = brain.state.snapshot().active_view else {
        panic!("expected waiting private list view");
    };
    let titles: Vec<_> = sections
        .iter()
        .flat_map(|s| &s.items)
        .map(|i| i.title.as_str())
        .collect();
    assert_eq!(titles, vec!["Working…"]);

    // Hidden Ok completion clears any stale pending error.
    let seq = brain.workers.connections.generation.load(Ordering::Acquire);
    brain.workers.connections.pending_error = Some((epoch, Instant::now(), Error::Offline));
    brain.state.hide(true, SimInstant(5_000));
    brain.finish_connection_job(epoch, seq, owner.clone(), Ok(vec![]), false);
    assert!(brain.workers.connections.pending_error.is_none());

    // Expired TTL and wrong epoch errors are discarded rather than displayed.
    brain.state.show(None, SimInstant(6_000), SimWallTime(6));
    brain.workers.connections.pending_error = Some((
        epoch,
        Instant::now() - PENDING_ERROR_TTL - std::time::Duration::from_secs(1),
        Error::Offline,
    ));
    brain.connection_action(StableCommandKey::new(ID, "manage"), "connections");
    drop(jobs.try_recv().unwrap());
    assert!(brain.workers.connections.pending_error.is_none());
    let Some(ViewNode::List { sections, .. }) = brain.state.snapshot().active_view else {
        panic!("expected waiting private list view");
    };
    let titles: Vec<_> = sections
        .iter()
        .flat_map(|s| &s.items)
        .map(|i| i.title.as_str())
        .collect();
    assert_eq!(titles, vec!["Working…"]);

    // Lock clears any pending error.
    brain.workers.connections.pending_error = Some((epoch, Instant::now(), Error::Offline));
    brain.change_lock(true);
    assert!(brain.workers.connections.pending_error.is_none());
}

#[test]
fn connect_completion_reopens_hidden_overlay_with_result() {
    use cast_platform::MockPlatformBackend;
    use cast_protocol::ViewNode;
    let (sender, _updates) = BrainSender::channel(0);
    sender.simulate_awake();
    let backend: Arc<dyn PlatformBackend> = Arc::new(MockPlatformBackend::default());
    let (mut state, plugins) = index_catalog(
        AeroCastConfig::default_for_profile(OsProfile::LinuxX11),
        &backend,
        vec![],
        &HashMap::new(),
        CatalogLoad::Startup,
    )
    .unwrap();
    state.show(None, SimInstant(0), SimWallTime(0));
    let mailbox = UiMailbox::new(state.snapshot(), |_| {});
    let store = Arc::new(Mutex::new(None));
    let mut brain = BrainHost {
        state,
        plugins,
        mailbox,
        backend,
        boot_instant: Instant::now(),
        workers: Workers::new(&sender, store.clone()),
        store,
        sender,
    };
    let owner = PluginId::new(ID);
    let epoch = brain.state.lock_epoch();
    brain.connection_action(StableCommandKey::new(ID, "manage"), "connections");
    let seq = brain.workers.connections.generation.load(Ordering::Acquire);
    brain.state.hide(false, brain.now_monotonic());
    assert!(!brain.state.is_visible());

    let picker_row = Row {
        checked: Some(false),
        ..Row::new("Family", "", "Select", Intent::manage())
    };
    brain.finish_connection_job(epoch, seq, owner, Ok(vec![picker_row]), true);
    assert!(brain.state.is_visible());
    assert!(brain.workers.connections.pending_error.is_none());
    let Some(ViewNode::List {
        sections,
        checklist: Some(c),
        ..
    }) = brain.state.snapshot().active_view
    else {
        panic!("expected checklist view");
    };
    assert_eq!(c.total, 1);
    assert_eq!(sections[0].items[0].title, "Family");
}
impl BrainHost {
    pub(super) fn connection_action(&mut self, key: StableCommandKey, action: &str) {
        let owner = PluginId::new(ID);
        let epoch = self.state.lock_epoch();
        if !self.state.plugins().is_active(&owner) || epoch % 2 != 0 || epoch != self.sender.epoch()
        {
            return;
        }
        if !self.sender.monitored.load(Ordering::Acquire) {
            self.state.show_toast(
                ToastStyle::Warning,
                "Connections require session monitoring",
                None,
            );
            return;
        }
        let lane = &mut self.workers.connections;
        let command = key.command_id().unwrap_or_default();
        let mut removed = None;
        let intent = match action {
            "connections" if key.plugin_id() == Some("builtin.settings") || command == "manage" => {
                Intent::manage()
            }
            "connections"
                if cast_connections::available()
                    .iter()
                    .any(|d| d.id == command) =>
            {
                Intent::feature(command.into())
            }
            _ if self.state.private_owner() == Some(owner.clone())
                && key.plugin_id() == Some(ID)
                && self.state.is_visible() =>
            {
                let Some((intent, list)) = lane.take_action(command, action) else {
                    return;
                };
                removed = Some(list);
                intent
            }
            _ => return,
        };
        if action == "connections" && lane.active.is_none() {
            if let Some((err_epoch, when, err)) = lane.pending_error {
                if err_epoch == epoch && when.elapsed() <= PENDING_ERROR_TTL {
                    let rows = lane.display(vec![error_row(err)]);
                    self.state.show_private_list(owner.clone(), rows);
                    if self.state.private_owner() == Some(owner.clone()) {
                        self.workers.connections.pending_error = None;
                    }
                    return;
                }
                lane.pending_error = None;
            }
        }
        // Quick picker edits re-render in place: no placeholder, so the
        // filter text and cursor survive.
        let quick = intent.is_quick();
        let bring_to_front = intent.is_connect();
        if !quick {
            let waiting = lane.display(vec![Row {
                icon: "refresh-cw",
                ..Row::new(
                    "Working…",
                    "If your browser opens, finish signing in there, then come back here. Press Enter to cancel.",
                    "Cancel",
                    Intent::cancel(),
                )
            }]);
            self.state.show_private_list(owner.clone(), waiting);
        }
        let Some(ticket) = self
            .state
            .current_ticket()
            .filter(|_| self.state.private_owner() == Some(owner.clone()))
        else {
            return;
        };
        // Returning from the system browser reattaches to the pending flow.
        if lane.active.replace(ticket).is_some() && action == "connections" {
            return;
        }
        lane.reuse_keys = quick;
        lane.pending_error = None;
        self.workers.agenda.clear();
        self.state.clear_root_calendar();
        let generation = lane.generation.clone();
        let seq = generation.fetch_add(1, Ordering::AcqRel) + 1;
        let sender = self.sender.clone();
        let backend = self.backend.clone();
        let session = lane.session.clone();
        let queue = lane.queue();
        let job = move || {
            let cancelled = || {
                sender.epoch() != epoch
                    || generation.load(Ordering::Acquire) != seq
                    || !sender.monitored.load(Ordering::Acquire)
            };
            if cancelled() {
                return;
            }
            let mut current = session.lock().unwrap().take().unwrap_or_default();
            let mut copy = None;
            let result = (|| {
                let mut store = connection_store(&sender)?;
                current.run_action(
                    &mut store,
                    intent,
                    &cancelled,
                    &|url| {
                        if cancelled() {
                            return Err(Error::Cancelled);
                        }
                        backend.open_url_or_path(url).map_err(|_| Error::Offline)
                    },
                    |value| copy = Some(value),
                )
            })();
            {
                let mut slot = session.lock().unwrap();
                if cancelled() {
                    return;
                }
                if !matches!(result, Err(Error::Locked)) {
                    *slot = Some(current);
                }
            }
            let _ = sender.tx.send(Box::new(move |brain| {
                if let Some(mut value) = copy
                    && result.is_ok()
                    && brain.sender.epoch() == epoch
                    && brain.sender.monitored.load(Ordering::Acquire)
                    && brain.workers.connections.generation.load(Ordering::Acquire) == seq
                    && brain.workers.connections.active.is_some()
                    && brain.state.same_frame(ticket)
                    && brain.state.plugins().is_active(&owner)
                    && brain.state.lock_epoch() == epoch
                    && brain.state.is_visible()
                    && brain.state.private_owner() == Some(owner.clone())
                {
                    brain.clipboard(std::mem::take(&mut *value), true, None);
                }
                brain.finish_connection_job(epoch, seq, owner, result, bring_to_front);
            }));
        };
        if queue.try_send(Box::new(job)).is_err() {
            lane.active = None;
            lane.reuse_keys = false;
            if quick && let Some(list) = removed {
                lane.intents.insert(command.to_owned(), list);
            }
            self.state
                .show_toast(ToastStyle::Warning, "Connections busy · Try again", None);
        }
    }

    fn finish_connection_job(
        &mut self,
        epoch: u64,
        seq: u64,
        owner: PluginId,
        result: Result<Vec<Row>, Error>,
        bring_to_front: bool,
    ) {
        let Some(ticket) = ({
            let lane = &mut self.workers.connections;
            if self.sender.epoch() != epoch || lane.generation.load(Ordering::Acquire) != seq {
                return;
            }
            lane.active.take()
        }) else {
            return;
        };
        if bring_to_front && !matches!(result, Err(Error::Cancelled)) {
            let visible = self.state.is_visible()
                || self.state.show(None, self.now_monotonic(), self.now_wall());
            if visible {
                self.state.clear_stashed_form();
                let err_copy = result.as_ref().err().copied();
                let rows = self
                    .workers
                    .connections
                    .display(result.unwrap_or_else(|e| vec![error_row(e)]));
                let displayed = if self.state.same_frame(ticket)
                    && self.state.private_owner() == Some(owner.clone())
                {
                    self.state.reconcile_private_list(ticket, &owner, rows)
                } else {
                    self.state.show_private_list(owner.clone(), rows);
                    self.state.private_owner() == Some(owner)
                };
                if displayed {
                    self.workers.connections.pending_error = None;
                    self.publish_snapshot();
                    return;
                }
                if let Some(e) = err_copy {
                    self.workers.connections.pending_error = Some((epoch, Instant::now(), e));
                }
                return;
            }
            // If locked or blur-bouncing, fall through so `pending_error` is preserved.
        }
        let lane = &mut self.workers.connections;
        let hidden = !self.state.is_visible();
        let attached =
            self.state.same_frame(ticket) && self.state.private_owner() == Some(owner.clone());
        if hidden || !attached {
            match result {
                Err(Error::Cancelled) => {}
                Err(e) => {
                    lane.pending_error = Some((epoch, Instant::now(), e));
                }
                Ok(_) => lane.pending_error = None,
            }
            if !attached {
                return;
            }
        } else {
            lane.pending_error = None;
        }
        let rows = lane.display(result.unwrap_or_else(|e| vec![error_row(e)]));
        if self.state.reconcile_private_list(ticket, &owner, rows) {
            self.publish_snapshot();
        }
    }
}
