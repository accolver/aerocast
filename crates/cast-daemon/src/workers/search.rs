//! One active search and one replaceable pending job; keystrokes never wait for I/O.
use super::*;
use cast_core::QueryTicket;
use cast_protocol::{EmptyState, FrameId, ItemId, ListItem, ListSection, ViewNode};
use std::collections::BTreeMap;

#[cfg(test)]
impl Workers {
    pub(crate) fn enqueue_for_test(&self, job: impl FnOnce() + Send + 'static) {
        self.actions.send(Box::new(job)).unwrap();
    }
}

#[cfg(test)]
impl BrainHost {
    pub(crate) fn lock_for_test(&mut self) {
        self.change_lock(true);
    }
}

pub(super) struct Lane {
    active: Option<(QueryTicket, Option<String>)>,
    version: Arc<AtomicU64>,
    pending: Arc<Mutex<Option<Job>>>,
    wake: SyncSender<()>,
}

impl Lane {
    pub(super) fn replace(&self, job: Option<Job>) {
        *self.pending.lock().unwrap() = job;
        let _ = self.wake.try_send(());
    }

    pub(super) fn new() -> Self {
        let (wake, rx) = sync_channel(1);
        let pending = Arc::new(Mutex::new(None::<Job>));
        let jobs = pending.clone();
        std::thread::spawn(move || {
            for () in rx {
                let job = jobs.lock().unwrap().take();
                if let Some(job) = job {
                    job();
                }
            }
        });
        Self {
            active: None,
            version: Arc::default(),
            pending,
            wake,
        }
    }

    pub(super) fn cancellation(&self) -> impl Fn() -> bool + Send + 'static {
        let version = self.version.clone();
        let expected = version.load(Ordering::Acquire);
        move || version.load(Ordering::Acquire) != expected
    }
}

impl BrainHost {
    pub(crate) fn sync_search(&mut self) {
        self.sync_calendar();
        enum Target {
            Pushed(QueryTicket, PluginId, String, Option<String>),
            Grid(QueryTicket, PluginId, String, Option<String>, FrameId),
            RootFiles(QueryTicket, String, bool),
        }
        let target = if let Some((ticket, owner, query)) = self.state.active_search() {
            let owner = owner.clone();
            let query = query.to_owned();
            let filter = match self.state.snapshot().active_view {
                Some(ViewNode::List {
                    filter: Some(f), ..
                }) => Some(f.selected),
                _ => None,
            };
            Some(Target::Pushed(ticket, owner, query, filter))
        } else if let Some((ticket, owner, query, filter)) = self.state.active_grid_query() {
            let owner = owner.clone();
            let query = query.to_owned();
            let filter = filter.map(str::to_owned);
            match self.state.snapshot().active_view {
                Some(ViewNode::Grid { frame_id, .. }) => {
                    Some(Target::Grid(ticket, owner, query, filter, frame_id))
                }
                _ => None,
            }
        } else if !self.state.is_scoped_root_query() {
            self.state.active_root_query().and_then(|(ticket, query)| {
                let q = query.trim();
                let is_path = q == "~" || q.starts_with("~/") || q.starts_with('/');
                if !is_path && q.len() < 2 {
                    return None;
                }
                if query.len() > cast_platform::MAX_SEARCH_QUERY_BYTES
                    || query.chars().any(char::is_control)
                {
                    return None;
                }
                Some(Target::RootFiles(ticket, query.to_owned(), is_path))
            })
        } else {
            None
        };

        let current = target.as_ref().map(|t| match t {
            Target::Pushed(ticket, _, _, filter) | Target::Grid(ticket, _, _, filter, _) => {
                (*ticket, filter.clone())
            }
            Target::RootFiles(ticket, ..) => (*ticket, None),
        });
        let lane = &mut self.workers.search;
        if current == lane.active {
            return;
        }
        lane.active = current;
        lane.version.fetch_add(1, Ordering::AcqRel);
        lane.pending.lock().unwrap().take();
        let Some(target) = target else {
            return;
        };

        match target {
            Target::Pushed(ticket, owner, query, filter) => {
                if owner.as_str() == "builtin.calendar" {
                    return;
                }
                let Some(plugin) = self.plugins.get(&owner).cloned() else {
                    self.state
                        .finish_search(ticket, Err("Provider unavailable".into()));
                    return;
                };
                if query.trim().is_empty() && !plugin.search_on_empty() {
                    return;
                }
                let stale = lane.cancellation();
                let invalid = self.cancellation();
                let cancelled = move || stale() || invalid();
                let sender = self.sender.clone();
                let job = move || {
                    // Coalesce rapid edits before launching a native process.
                    if !matches!(
                        owner.as_str(),
                        "builtin.settings" | "builtin.shortcuts" | "builtin.themes"
                    ) {
                        std::thread::sleep(std::time::Duration::from_millis(60));
                    }
                    if cancelled() {
                        return;
                    }
                    // Settings includes every built-in provider after the preference rows.
                    let limit = match owner.as_str() {
                        "builtin.settings" | "builtin.shortcuts" => 4096,
                        _ => 50,
                    };
                    let rows = plugin.search_with_filter(&query, filter.as_deref(), limit, &cancelled);
                    if cancelled() {
                        return;
                    }
                    let _ = sender.tx.send(Box::new(move |brain| {
                        if !cancelled() && brain.state.finish_search(ticket, rows) {
                            brain.publish_snapshot();
                        }
                    }));
                };
                let lane = &self.workers.search;
                *lane.pending.lock().unwrap() = Some(Box::new(job));
                let _ = lane.wake.try_send(());
            }
            Target::Grid(ticket, owner, query, filter, frame_id) => {
                let Some(plugin) = self.plugins.get(&owner).cloned() else {
                    self.state.set_grid_item_payloads(frame_id, HashMap::new());
                    self.state.set_grid_sections(frame_id, Vec::new(), false);
                    self.state.set_grid_empty_state(
                        frame_id,
                        Some(EmptyState {
                            title: "Search failed".into(),
                            description: "Provider unavailable".into(),
                        }),
                    );
                    return;
                };
                if query.trim().is_empty() && !plugin.search_on_empty() {
                    self.state.set_grid_sections(frame_id, Vec::new(), false);
                    return;
                }
                let stale = lane.cancellation();
                let invalid = self.cancellation();
                let cancelled = move || stale() || invalid();
                let sender = self.sender.clone();
                let expected_filter = filter.clone();
                let debounce_ms = if query.is_empty() { 0 } else { 40 };
                let job = move || {
                    if debounce_ms > 0 {
                        std::thread::sleep(std::time::Duration::from_millis(debounce_ms));
                    }
                    if cancelled() {
                        return;
                    }
                    let rows =
                        plugin.search_with_filter(&query, filter.as_deref(), 100, &cancelled);
                    if cancelled() {
                        return;
                    }
                    let _ = sender.tx.send(Box::new(move |brain| {
                        if cancelled()
                            || !brain.state.plugins().is_active(&owner)
                            || brain
                                .state
                                .active_grid_query()
                                .map(|(t, _, _, f)| (t, f.map(str::to_owned)))
                                != Some((ticket, expected_filter))
                        {
                            return;
                        }
                        match rows {
                            Ok(entries) => {
                                let mut sections: Vec<ListSection> = Vec::new();
                                let mut payloads: HashMap<ItemId, BTreeMap<String, String>> =
                                    HashMap::new();
                                for (idx, row) in entries.into_iter().take(100).enumerate() {
                                    if row.plugin_id != owner
                                        || row.stable_key.plugin_id() != Some(owner.as_str())
                                        || row.actions.is_empty()
                                        || row.actions[0].destructive
                                        || row
                                            .payload
                                            .get("needs_confirmation")
                                            .is_some_and(|v| v == "true")
                                    {
                                        continue;
                                    }
                                    let item_id = ItemId(format!("grid:{}:{idx}", frame_id.0));
                                    payloads.insert(item_id.clone(), row.payload);
                                    let item = ListItem {
                                        id: item_id,
                                        stable_key: row.stable_key,
                                        title: row.title,
                                        subtitle: row.subtitle,
                                        icon: row.icon,
                                        accessories: Vec::new(),
                                        actions: row.actions,
                                    };
                                    let section_title =
                                        (!row.category.is_empty()).then_some(row.category);
                                    if let Some(last) =
                                        sections.last_mut().filter(|s| s.title == section_title)
                                    {
                                        last.items.push(item);
                                    } else {
                                        sections.push(ListSection {
                                            title: section_title,
                                            items: vec![item],
                                        });
                                    }
                                }
                                brain.state.set_grid_item_payloads(frame_id, payloads);
                                brain.state.set_grid_sections(frame_id, sections, false);
                                brain.state.set_grid_empty_state(frame_id, None);
                            }
                            Err(err) => {
                                brain.state.set_grid_item_payloads(frame_id, HashMap::new());
                                brain.state.set_grid_sections(frame_id, Vec::new(), false);
                                brain.state.set_grid_empty_state(
                                    frame_id,
                                    Some(EmptyState {
                                        title: "Search failed".into(),
                                        description: err,
                                    }),
                                );
                            }
                        }
                        brain.publish_snapshot();
                    }));
                };
                let lane = &self.workers.search;
                *lane.pending.lock().unwrap() = Some(Box::new(job));
                let _ = lane.wake.try_send(());
            }
            Target::RootFiles(ticket, query, is_path) => {
                let search = &self.state.config().search;
                let provider = |name: &str, enabled: bool| {
                    let id = PluginId::new(name);
                    if enabled && self.state.plugins().is_active(&id)
                        && !search.disabled_commands.contains(&format!("{name}:search"))
                    {
                        self.plugins.get(&id).cloned()
                    } else {
                        None
                    }
                };
                let files = provider("builtin.files", search.include_files);
                let contacts = provider("builtin.contacts", search.include_contacts && !is_path);
                if files.is_none() && contacts.is_none() {
                    return;
                }
                let limit = if is_path { 50 } else { 12 };
                let debounce_ms = if is_path { 0 } else { 80 };
                let stale = lane.cancellation();
                let invalid = self.cancellation();
                let cancelled = move || stale() || invalid();
                let sender = self.sender.clone();
                let job = move || {
                    if debounce_ms > 0 {
                        std::thread::sleep(std::time::Duration::from_millis(debounce_ms));
                    }
                    if cancelled() {
                        return;
                    }
                    let mut rows = files.and_then(|p| p.search_root(&query, limit, &cancelled).ok())
                        .unwrap_or_default();
                    if let Some(contacts) = contacts
                        && !cancelled()
                        && let Ok(matches) = contacts.search(&query, 5, &cancelled)
                    {
                        rows.extend(matches);
                    }
                    if cancelled() || rows.is_empty() {
                        return;
                    }
                    let _ = sender.tx.send(Box::new(move |brain| {
                        if !cancelled() && brain.state.set_root_file_results(ticket, rows) {
                            brain.publish_snapshot();
                        }
                    }));
                };
                let lane = &self.workers.search;
                *lane.pending.lock().unwrap() = Some(Box::new(job));
                let _ = lane.wake.try_send(());
            }
        }
    }
}
