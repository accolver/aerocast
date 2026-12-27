//! One active search and one replaceable pending job; keystrokes never wait for I/O.
use super::*;
use cast_core::QueryTicket;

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
    active: Option<QueryTicket>,
    version: Arc<AtomicU64>,
    pending: Arc<Mutex<Option<Job>>>,
    wake: SyncSender<()>,
}

impl Lane {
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
        enum Target<'a> {
            Pushed(QueryTicket, &'a PluginId, &'a str),
            RootFiles(QueryTicket, &'a str, bool),
        }
        let target = if let Some((ticket, owner, query)) = self.state.active_search() {
            Some(Target::Pushed(ticket, owner, query))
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
                let files_id = PluginId::new("builtin.files");
                if !self.state.plugins().is_active(&files_id)
                    || !self.plugins.contains_key(&files_id)
                {
                    return None;
                }
                Some(Target::RootFiles(ticket, query, is_path))
            })
        } else {
            None
        };

        let current = target.as_ref().map(|t| match t {
            Target::Pushed(ticket, ..) | Target::RootFiles(ticket, ..) => *ticket,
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
            Target::Pushed(ticket, owner, query) => {
                if query.trim().is_empty() {
                    return;
                }
                let Some(plugin) = self.plugins.get(owner).cloned() else {
                    self.state
                        .finish_search(ticket, Err("Provider unavailable".into()));
                    return;
                };
                let query = query.to_owned();
                let stale = lane.cancellation();
                let invalid = self.cancellation();
                let cancelled = move || stale() || invalid();
                let sender = self.sender.clone();
                let job = move || {
                    // Coalesce rapid edits before launching a native process.
                    std::thread::sleep(std::time::Duration::from_millis(60));
                    if cancelled() {
                        return;
                    }
                    let rows = plugin.search(&query, 50, &cancelled);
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
            Target::RootFiles(ticket, query, is_path) => {
                let files_id = PluginId::new("builtin.files");
                let Some(plugin) = self.plugins.get(&files_id).cloned() else {
                    return;
                };
                let query = query.to_owned();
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
                    let Ok(rows) = plugin.search(&query, limit, &cancelled) else {
                        return;
                    };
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
