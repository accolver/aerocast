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
        let search = self.state.active_search();
        let current = search.map(|(ticket, ..)| ticket);
        let lane = &mut self.workers.search;
        if current == lane.active {
            return;
        }
        lane.active = current;
        lane.version.fetch_add(1, Ordering::AcqRel);
        lane.pending.lock().unwrap().take();
        let Some((ticket, owner, query)) = search else {
            return;
        };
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
}
