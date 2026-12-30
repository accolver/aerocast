//! Single writer for grants, rotation and resource selection. Never borrow the
//! catalog or the shared database while waiting on a browser or provider.
use super::*;
use cast_connections::{Error, Intent, Row, Session};
use cast_core::{PrivateRow, QueryTicket};
use cast_plugins_builtin::connections::ID;
use cast_protocol::{ActionId, ActionNode, IconSpec, ItemId, ListItem, StableCommandKey};

const PENDING_ERROR_TTL: std::time::Duration = std::time::Duration::from_secs(300);

#[derive(Default)]
pub(super) struct Lane {
    session: Arc<Mutex<Option<Session>>>,
    queue: Option<SyncSender<Job>>,
    generation: Arc<AtomicU64>,
    intents: HashMap<String, Intent>,
    active: Option<QueryTicket>,
    pending_error: Option<(u64, Instant, Error)>,
}

impl Lane {
    pub(super) fn purge(&mut self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        self.intents.clear();
        self.active = None;
        self.pending_error = None;
        // A busy worker drops its local session when it observes cancellation.
        self.session.lock().unwrap().take();
    }
    fn display(&mut self, rows: Vec<Row>) -> Vec<PrivateRow> {
        self.intents.clear();
        rows.into_iter()
            .filter_map(|r| {
                let mut bytes = [0; 16];
                getrandom::fill(&mut bytes).ok()?;
                let key = format!("row-{:032x}", u128::from_le_bytes(bytes));
                self.intents.insert(key.clone(), r.intent);
                Some(PrivateRow {
                    group: None,
                    image_request: None,
                    image_detail: None,
                    characters: 0,
                    words: 0,
                    pinned: false,
                    preview: Zeroizing::new(format!("{}\n\n{}", r.title, r.detail)),
                    item: ListItem {
                        stable_key: StableCommandKey::new(ID, &key),
                        id: ItemId(key),
                        title: r.title,
                        subtitle: Some(r.detail),
                        icon: IconSpec::Symbol("settings".into()),
                        accessories: vec![],
                        actions: vec![ActionNode {
                            id: ActionId("choose".into()),
                            title: r.action.into(),
                            shortcut: Some("Enter".into()),
                            destructive: false,
                            section: None,
                        }],
                    },
                })
            })
            .collect()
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

    // Exercise the real hidden-completion handler: Denied is captured, Cancelled is ignored.
    brain.connection_action(StableCommandKey::new(ID, "manage"), "connections");
    assert!(brain.workers.connections.active.is_some());
    let seq = brain.workers.connections.generation.load(Ordering::Acquire);
    brain.state.hide(true, SimInstant(1_000));
    brain.finish_connection_job(epoch, seq, owner.clone(), Err(Error::Cancelled));
    assert!(brain.workers.connections.pending_error.is_none());

    brain.state.show(None, SimInstant(2_000), SimWallTime(2));
    assert!(brain.state.is_visible());
    brain.connection_action(StableCommandKey::new(ID, "manage"), "connections");
    assert!(brain.workers.connections.active.is_some());
    let seq = brain.workers.connections.generation.load(Ordering::Acquire);
    brain.state.hide(true, SimInstant(3_000));
    brain.finish_connection_job(epoch, seq, owner.clone(), Err(Error::Denied));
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
    let Some(ViewNode::List { sections, .. }) = brain.state.snapshot().active_view else {
        panic!("expected waiting private list view");
    };
    let titles: Vec<_> = sections
        .iter()
        .flat_map(|s| &s.items)
        .map(|i| i.title.as_str())
        .collect();
    assert_eq!(titles, vec!["Cancel"]);

    // Hidden Ok completion clears any stale pending error.
    let seq = brain.workers.connections.generation.load(Ordering::Acquire);
    brain.workers.connections.pending_error = Some((epoch, Instant::now(), Error::Offline));
    brain.state.hide(true, SimInstant(5_000));
    brain.finish_connection_job(epoch, seq, owner.clone(), Ok(vec![]));
    assert!(brain.workers.connections.pending_error.is_none());

    // Expired TTL and wrong epoch errors are discarded rather than displayed.
    brain.state.show(None, SimInstant(6_000), SimWallTime(6));
    brain.workers.connections.pending_error = Some((
        epoch,
        Instant::now() - PENDING_ERROR_TTL - std::time::Duration::from_secs(1),
        Error::Offline,
    ));
    brain.connection_action(StableCommandKey::new(ID, "manage"), "connections");
    assert!(brain.workers.connections.pending_error.is_none());
    let Some(ViewNode::List { sections, .. }) = brain.state.snapshot().active_view else {
        panic!("expected waiting private list view");
    };
    let titles: Vec<_> = sections
        .iter()
        .flat_map(|s| &s.items)
        .map(|i| i.title.as_str())
        .collect();
    assert_eq!(titles, vec!["Cancel"]);

    // Lock clears any pending error.
    brain.workers.connections.pending_error = Some((epoch, Instant::now(), Error::Offline));
    brain.change_lock(true);
    assert!(brain.workers.connections.pending_error.is_none());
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
            "choose" if self.state.private_owner() == Some(owner.clone()) => {
                let Some(intent) = lane.intents.remove(command) else {
                    return;
                };
                intent
            }
            _ => return,
        };
        if action == "connections" && lane.active.is_none() {
            if let Some((err_epoch, when, err)) = lane.pending_error {
                if err_epoch == epoch && when.elapsed() <= PENDING_ERROR_TTL {
                    let rows = lane.display(vec![Row {
                        title: message(err).into(),
                        detail: "Manage Connections".into(),
                        action: "Back",
                        intent: Intent::manage(),
                    }]);
                    self.state.show_private_list(owner.clone(), rows);
                    if self.state.private_owner() == Some(owner.clone()) {
                        self.workers.connections.pending_error = None;
                    }
                    return;
                }
                lane.pending_error = None;
            }
        }
        let waiting = lane.display(vec![Row {
            title: "Cancel".into(),
            detail: "Working… If sign-in opens, return here to finish setup.".into(),
            action: "Cancel",
            intent: Intent::cancel(),
        }]);
        self.state.show_private_list(owner.clone(), waiting);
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
        lane.pending_error = None;
        let generation = lane.generation.clone();
        let seq = generation.fetch_add(1, Ordering::AcqRel) + 1;
        let sender = self.sender.clone();
        let backend = self.backend.clone();
        let session = lane.session.clone();
        let queue = lane.queue.get_or_insert_with(|| bounded_lane(2));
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
            let result = (|| {
                #[cfg(not(test))]
                let mut store = Store::open(&store_path()).map_err(|_| Error::Locked)?;
                #[cfg(test)]
                let mut store = Store::memory().map_err(|_| Error::Locked)?;
                history::unlock_secrets(&mut store, epoch, &sender).map_err(|_| Error::Locked)?;
                current.run(&mut store, intent, &cancelled, &|url| {
                    if cancelled() {
                        return Err(Error::Cancelled);
                    }
                    backend.open_url_or_path(url).map_err(|_| Error::Offline)
                })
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
                brain.finish_connection_job(epoch, seq, owner, result);
            }));
        };
        if queue.try_send(Box::new(job)).is_err() {
            lane.active = None;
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
    ) {
        let lane = &mut self.workers.connections;
        if self.sender.epoch() != epoch || lane.generation.load(Ordering::Acquire) != seq {
            return;
        }
        let Some(ticket) = lane.active.take() else {
            return;
        };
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
        let rows = lane.display(result.unwrap_or_else(|e| {
            vec![Row {
                title: message(e).into(),
                detail: "Manage Connections".into(),
                action: "Back",
                intent: Intent::manage(),
            }]
        }));
        if self.state.reconcile_private_list(ticket, &owner, rows) {
            self.publish_snapshot();
        }
    }
}
