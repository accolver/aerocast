use super::*;
use std::sync::{Mutex, Weak, mpsc};
use std::time::{Duration, Instant};

mod desktop;

const ID: &str = "builtin.focus";
const TITLE: &str = "Timers & Pomodoro Focus";
const MAX_SECONDS: u64 = 24 * 3600;

pub(super) fn plugin(
    config: &AeroCastConfig,
    backend: Arc<dyn PlatformBackend>,
) -> Box<dyn BuiltinPlugin> {
    Box::new(Focus::new(config, backend))
}

struct Focus {
    backend: Arc<dyn PlatformBackend>,
    work: u64,
    rest: Duration,
    apps: Vec<String>,
    state: Arc<Mutex<State>>,
    notify: fn(&str),
}

#[derive(Default)]
struct State {
    next: u64,
    running: BTreeMap<u64, Session>,
}

struct Session {
    phase: Phase,
    duration: u64,
    deadline: Instant,
    blocking: bool,
    // Removing a session disconnects its worker, including on plugin drop.
    _keep_alive: mpsc::Sender<()>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Timer,
    Work,
    Break,
}

impl Phase {
    fn label(self) -> &'static str {
        match self {
            Self::Timer => "Timer",
            Self::Work => "Pomodoro focus",
            Self::Break => "Pomodoro break",
        }
    }
}

fn seconds(input: &str) -> Option<u64> {
    let input = input.trim();
    let (number, factor) = match input.as_bytes().last()?.to_ascii_lowercase() {
        b's' => (&input[..input.len() - 1], 1),
        b'm' => (&input[..input.len() - 1], 60),
        b'h' => (&input[..input.len() - 1], 3600),
        _ => (input, 60),
    };
    let n = number.trim_end().parse::<u64>().ok()?.checked_mul(factor)?;
    (1..=MAX_SECONDS).contains(&n).then_some(n)
}

fn clock(s: u64) -> String {
    format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

fn row(title: String, subtitle: String, action: &str, label: &str, value: String) -> CatalogEntry {
    CatalogEntry {
        stable_key: StableCommandKey::new(ID, "sessions"),
        plugin_id: PluginId::new(ID),
        title,
        subtitle: Some(subtitle),
        keywords: vec![
            "timer".into(),
            "focus".into(),
            "pomodoro".into(),
            "countdown".into(),
        ],
        icon: IconSpec::Symbol("timer".into()),
        category: "Command".into(),
        priority: 10,
        actions: vec![ActionNode {
            id: ActionId(action.into()),
            title: label.into(),
            shortcut: Some("Enter".into()),
            destructive: false,
            section: None,
        }],
        payload: if value.is_empty() {
            BTreeMap::new()
        } else {
            BTreeMap::from([("value".into(), value)])
        },
    }
}

impl Focus {
    fn new(config: &AeroCastConfig, backend: Arc<dyn PlatformBackend>) -> Self {
        let get = |key: &str| {
            config
                .plugin_overrides
                .get(ID)?
                .preferences
                .get(key)
                .map(String::as_str)
        };
        let apps = get("blocked_apps")
            .unwrap_or_default()
            .split(',')
            .filter(|raw| !raw.chars().any(char::is_control))
            .map(str::trim)
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= 128
                    && s.trim() == *s
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._- ".contains(&b))
            })
            .filter(|s| !s.to_ascii_lowercase().contains("aerocast"))
            .take(16)
            .map(str::to_owned)
            .collect();
        Self {
            backend,
            work: get("focus_minutes").and_then(seconds).unwrap_or(25 * 60),
            rest: Duration::from_secs(get("break_minutes").and_then(seconds).unwrap_or(5 * 60)),
            apps,
            state: Arc::default(),
            notify: desktop::notify,
        }
    }

    fn can_block(&self) -> bool {
        !self.apps.is_empty() && desktop::supported(self.backend.profile())
    }

    fn start(
        &self,
        action: &str,
        duration: u64,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<String, String> {
        let blocking = action == "block";
        let phase = match action {
            "timer" => Phase::Timer,
            "focus" => Phase::Work,
            "block" if self.can_block() => Phase::Work,
            _ => return Err("Unavailable focus action".into()),
        };
        let mut state = self.state.lock().unwrap();
        if cancelled() {
            return Err("Cancelled".into());
        }
        if state.running.len() >= 16 {
            return Err("Stop a timer first (16 running)".into());
        }
        if phase == Phase::Work && state.running.values().any(|s| s.phase != Phase::Timer) {
            return Err("A Pomodoro is already running".into());
        }
        state.next += 1;
        let id = state.next;
        let (tx, rx) = mpsc::channel();
        let deadline = Instant::now() + Duration::from_secs(duration);
        let worker = Worker {
            state: Arc::downgrade(&self.state),
            id,
            duration,
            rest: self.rest,
            notify: self.notify,
            guard: blocking.then(|| (self.backend.clone(), self.apps.clone())),
        };
        std::thread::Builder::new()
            .name("focus".into())
            .spawn(move || worker.run(deadline, rx))
            .map_err(|e| format!("Could not start timer: {e}"))?;
        state.running.insert(
            id,
            Session {
                phase,
                duration,
                deadline,
                blocking,
                _keep_alive: tx,
            },
        );
        Ok(format!("{} started · {}", phase.label(), clock(duration)))
    }
}

struct Worker {
    state: Weak<Mutex<State>>,
    id: u64,
    duration: u64,
    rest: Duration,
    notify: fn(&str),
    guard: Option<(Arc<dyn PlatformBackend>, Vec<String>)>,
}

impl Worker {
    fn run(mut self, mut deadline: Instant, rx: mpsc::Receiver<()>) {
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if !remaining.is_zero() {
                let wait = if self.guard.is_some() {
                    remaining.min(Duration::from_secs(1))
                } else {
                    remaining
                };
                if rx.recv_timeout(wait) != Err(mpsc::RecvTimeoutError::Timeout) {
                    return;
                }
                if let Some((backend, apps)) = &self.guard {
                    desktop::hide_matching(backend.as_ref(), apps, &|| {
                        Instant::now() < deadline
                            && matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty))
                    });
                }
                continue;
            }
            let Some(state) = self.state.upgrade() else {
                return;
            };
            let message = {
                let mut state = state.lock().unwrap();
                let Some(session) = state.running.get_mut(&self.id) else {
                    return;
                };
                match session.phase {
                    Phase::Work => {
                        self.guard = None;
                        deadline = Instant::now() + self.rest;
                        session.deadline = deadline;
                        session.phase = Phase::Break;
                        session.blocking = false;
                        format!(
                            "Focus complete. Take a {} break.",
                            clock(self.rest.as_secs())
                        )
                    }
                    phase => {
                        state.running.remove(&self.id);
                        if phase == Phase::Timer {
                            format!("{} timer complete.", clock(self.duration))
                        } else {
                            "Break complete. Ready for another Pomodoro?".into()
                        }
                    }
                }
            };
            drop(state);
            (self.notify)(&message);
            if matches!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected)) {
                return;
            }
        }
    }
}

impl BuiltinPlugin for Focus {
    fn manifest(&self) -> PluginManifest {
        builtin_manifest(
            ID,
            TITLE,
            "Countdown timers and focus sessions",
            vec![CommandContribution {
                id: "sessions".into(),
                title: TITLE.into(),
                subtitle: None,
                mode: CommandMode::View,
                keywords: vec!["timer".into(), "pomodoro".into()],
                prefix: None,
                interval_secs: None,
                arguments: vec![],
                preferences: vec![],
            }],
        )
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        vec![row(
            TITLE.into(),
            "Start a countdown, focus or stop a session".into(),
            "open",
            "Open Timers",
            String::new(),
        )]
    }

    fn search_placeholder(&self, key: &StableCommandKey, action: &str) -> Option<&'static str> {
        (key.as_str() == "builtin.focus:sessions" && action == "open")
            .then_some("Duration (30s, 5m, 1h), focus or stop…")
    }

    fn search_on_empty(&self) -> bool {
        true
    }

    fn clear_session(&self) {
        self.state.lock().unwrap().running.clear();
    }

    fn search(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        if cancelled() || limit == 0 {
            return Ok(vec![]);
        }
        let mut rows = vec![];
        let query = query.trim().to_ascii_lowercase();
        let (kind, arg) = query
            .split_once(char::is_whitespace)
            .map_or((query.as_str(), ""), |(k, a)| (k, a.trim()));
        let custom = if kind == "stop" {
            None
        } else {
            let duration = match kind {
                "" | "timer" | "focus" | "pomodoro" => arg,
                _ => query.as_str(),
            };
            if duration.is_empty() {
                None
            } else {
                Some(seconds(duration).ok_or("Use 1s to 24h, e.g. 10m or focus 45m")?)
            }
        };
        let state = self.state.lock().unwrap();
        let full = state.running.len() >= 16;
        let focusing = state.running.values().any(|s| s.phase != Phase::Timer);
        if matches!(kind, "" | "stop") || (focusing && matches!(kind, "focus" | "pomodoro")) || full
        {
            for (id, session) in &state.running {
                if !full && matches!(kind, "focus" | "pomodoro") && session.phase == Phase::Timer {
                    continue;
                }
                if kind == "stop" && !arg.is_empty() {
                    let haystack = format!("{} #{id}", session.phase.label()).to_ascii_lowercase();
                    if !haystack.contains(arg) {
                        continue;
                    }
                }
                let left = session.deadline.saturating_duration_since(Instant::now());
                let suffix = if session.blocking {
                    " · blocking apps"
                } else {
                    ""
                };
                let mut item = row(
                    format!("{} #{id}", session.phase.label()),
                    format!(
                        "{} remaining{suffix}",
                        clock(left.as_secs() + u64::from(left.subsec_nanos() != 0))
                    ),
                    "status",
                    "Check Time Remaining",
                    id.to_string(),
                );
                if session.phase == Phase::Timer && !full {
                    item.actions.push(ActionNode {
                        id: ActionId("duplicate".into()),
                        title: format!("Start Another {} Timer", clock(session.duration)),
                        shortcut: None,
                        destructive: false,
                        section: None,
                    });
                }
                item.actions.push(ActionNode {
                    id: ActionId("stop".into()),
                    title: "Stop Session…".into(),
                    shortcut: Some("Mod+Enter".into()),
                    destructive: true,
                    section: None,
                });
                rows.push(item);
            }
        }
        drop(state);
        if kind != "stop" && !full {
            if !matches!(kind, "focus" | "pomodoro") {
                let n = custom.unwrap_or(300);
                rows.push(row(
                    format!("Start timer · {}", clock(n)),
                    "Notify when finished".into(),
                    "timer",
                    "Start Timer",
                    format!("{n}s"),
                ));
            }
            if kind != "timer" && !focusing {
                let n = custom.unwrap_or(self.work);
                let title = format!(
                    "Pomodoro · {} focus + {} break",
                    clock(n),
                    clock(self.rest.as_secs())
                );
                rows.push(row(
                    title.clone(),
                    "No app blocking".into(),
                    "focus",
                    "Start Focus",
                    format!("{n}s"),
                ));
                if self.can_block() {
                    rows.push(row(
                        format!("{title} · Block apps"),
                        format!("Hide or minimize: {}", self.apps.join(", ")),
                        "block",
                        "Start and Block Apps",
                        format!("{n}s"),
                    ));
                }
            }
        }
        rows.truncate(limit);
        Ok(rows)
    }

    fn execute(
        &self,
        key: &StableCommandKey,
        action: &str,
        payload: &BTreeMap<String, String>,
        text: Option<&str>,
    ) -> PluginActionOutcome {
        self.execute_cancellable(key, action, payload, text, &|| false)
    }

    fn execute_cancellable(
        &self,
        key: &StableCommandKey,
        action: &str,
        payload: &BTreeMap<String, String>,
        _: Option<&str>,
        cancelled: &dyn Fn() -> bool,
    ) -> PluginActionOutcome {
        if cancelled() {
            return PluginActionOutcome::Error("Cancelled".into());
        }
        if key.as_str() != "builtin.focus:sessions" {
            return PluginActionOutcome::Error("Unknown command".into());
        }
        if payload.is_empty()
            && let Some(placeholder) = self.search_placeholder(key, action)
        {
            return PluginActionOutcome::PushSearch {
                placeholder: placeholder.into(),
            };
        }
        let value = payload.get("value").map(String::as_str).unwrap_or_default();
        let result = if matches!(action, "status" | "duplicate") {
            let state = self.state.lock().unwrap();
            let Some(session) = value
                .parse::<u64>()
                .ok()
                .and_then(|id| state.running.get(&id))
            else {
                return PluginActionOutcome::Error("Session already ended".into());
            };
            if action == "status" {
                let left = session.deadline.saturating_duration_since(Instant::now());
                return PluginActionOutcome::Done {
                    hide_overlay: false,
                    hud: None,
                    toast: Some(format!(
                        "{} · {} remaining",
                        session.phase.label(),
                        clock(left.as_secs() + u64::from(left.subsec_nanos() != 0))
                    )),
                };
            }
            if session.phase != Phase::Timer || session.deadline <= Instant::now() {
                return PluginActionOutcome::Error("Timer unavailable".into());
            }
            let duration = session.duration;
            drop(state);
            self.start("timer", duration, cancelled)
        } else if action == "stop" {
            value
                .parse::<u64>()
                .ok()
                .and_then(|id| self.state.lock().unwrap().running.remove(&id))
                .map(|s| format!("{} stopped", s.phase.label()))
                .ok_or_else(|| "Session already ended".into())
        } else if let Some(n) = seconds(value) {
            self.start(action, n, cancelled)
        } else {
            Err("Invalid duration".into())
        };
        match result {
            Ok(hud) => PluginActionOutcome::Done {
                hide_overlay: true,
                hud: Some(hud),
                toast: None,
            },
            Err(e) => PluginActionOutcome::Error(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cast_platform::MockPlatformBackend;

    #[test]
    fn durations_are_bounded() {
        assert_eq!(seconds("10"), Some(600));
        assert_eq!(seconds("30 s"), Some(30));
        assert_eq!(seconds("24H"), Some(MAX_SECONDS));
        for invalid in ["", "0", "-1", "25h", "10min", "18446744073709551615h", "💡"] {
            assert_eq!(seconds(invalid), None);
        }
    }

    #[test]
    fn active_timer_defaults_to_status_and_duplicates_only_live_sessions() {
        let focus = Focus::new(
            &AeroCastConfig::default_for_profile(cast_platform::OsProfile::LinuxX11),
            Arc::new(MockPlatformBackend::default()),
        );
        focus.start("timer", 180, &|| false).unwrap();
        let item = &focus.search("", 10, &|| false).unwrap()[0];
        let run = |action| focus.execute(&item.stable_key, action, &item.payload, None);
        assert_eq!(item.actions[0].id.0, "status");
        assert!(
            item.actions
                .iter()
                .any(|a| a.id.0 == "stop" && a.destructive)
        );
        assert!(matches!(
            run("status"),
            PluginActionOutcome::Done {
                hide_overlay: false,
                ..
            }
        ));
        assert!(matches!(run("duplicate"), PluginActionOutcome::Done { .. }));
        assert_eq!(focus.search("stop", 10, &|| false).unwrap().len(), 2);
        focus.clear_session();
        assert!(matches!(run("duplicate"), PluginActionOutcome::Error(_)));
    }

    #[test]
    fn concurrent_timers_stop_individually_and_clear_on_lock() {
        let focus = Focus::new(
            &AeroCastConfig::default_for_profile(cast_platform::OsProfile::LinuxX11),
            Arc::new(MockPlatformBackend::default()),
        );
        let run = |row: &CatalogEntry| {
            focus.execute(&row.stable_key, &row.actions[0].id.0, &row.payload, None)
        };
        let search = |q: &str| focus.search(q, 50, &|| false).unwrap();
        let rows = search("timer 2m");
        for _ in 0..2 {
            assert!(matches!(run(&rows[0]), PluginActionOutcome::Done { .. }));
        }
        let choices = search("stop");
        assert_eq!(choices.len(), 2);
        let choice = &choices[0];
        assert!(!choice.actions[0].destructive);
        let stop = choice.actions.iter().find(|a| a.id.0 == "stop").unwrap();
        assert!(stop.destructive);
        let stop_session = || focus.execute(&choice.stable_key, &stop.id.0, &choice.payload, None);
        assert!(matches!(stop_session(), PluginActionOutcome::Done { .. }));
        assert!(matches!(stop_session(), PluginActionOutcome::Error(_)));
        assert_eq!(search("stop").len(), 1);
        focus.clear_session();
        assert!(search("stop").is_empty());
    }

    #[test]
    fn configured_focus_is_exclusive_and_blocking_requires_opt_in() {
        let mut config = AeroCastConfig::default_for_profile(cast_platform::OsProfile::LinuxX11);
        config
            .plugin_overrides
            .entry(ID.into())
            .or_default()
            .preferences = BTreeMap::from([
            ("focus_minutes".into(), "40".into()),
            ("break_minutes".into(), "10".into()),
        ]);
        let focus = Focus::new(&config, Arc::new(MockPlatformBackend::default()));
        assert_eq!(focus.work, 2400);
        assert_eq!(focus.rest.as_secs(), 600);
        assert!(focus.start("block", 60, &|| false).is_err());
        assert!(focus.start("focus", 60, &|| true).is_err());
        assert!(focus.start("focus", 60, &|| false).is_ok());
        assert!(focus.start("focus", 60, &|| false).is_err());
    }

    #[test]
    fn expired_sessions_notify_once_per_phase_without_search() {
        static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());
        let state = Arc::new(Mutex::new(State::default()));
        for phase in [Phase::Timer, Phase::Work] {
            let (tx, rx) = mpsc::channel();
            let deadline = Instant::now();
            state.lock().unwrap().running.insert(
                1,
                Session {
                    phase,
                    duration: 1,
                    deadline,
                    blocking: false,
                    _keep_alive: tx,
                },
            );
            Worker {
                state: Arc::downgrade(&state),
                id: 1,
                duration: 10,
                rest: Duration::ZERO,
                notify: |msg| LOG.lock().unwrap().push(msg.into()),
                guard: None,
            }
            .run(deadline, rx);
            assert!(state.lock().unwrap().running.is_empty());
        }
        let log = LOG.lock().unwrap();
        assert_eq!(log.len(), 3);
        assert!(log[0].contains("timer complete"));
        assert!(log[1].contains("Focus complete"));
        assert!(log[2].contains("Break complete"));
    }

    #[test]
    fn stop_filters_running_sessions_and_respects_cancellation() {
        let focus = Focus::new(
            &AeroCastConfig::default_for_profile(cast_platform::OsProfile::LinuxX11),
            Arc::new(MockPlatformBackend::default()),
        );
        focus.start("timer", 120, &|| false).unwrap();
        focus.start("focus", 300, &|| false).unwrap();

        let timers = focus.search("stop timer", 10, &|| false).unwrap();
        assert_eq!(timers.len(), 1);
        assert!(timers[0].title.contains("Timer #1"));

        let by_id = focus.search("stop #1", 10, &|| false).unwrap();
        assert_eq!(by_id.len(), 1);
        assert!(by_id[0].title.contains("Timer #1"));

        let focuses = focus.search("stop focus", 10, &|| false).unwrap();
        assert_eq!(focuses.len(), 1);
        assert!(focuses[0].title.contains("Pomodoro focus #2"));

        // Cancellation must prevent stopping a session.
        let outcome = focus.execute_cancellable(
            &by_id[0].stable_key,
            "stop",
            &by_id[0].payload,
            None,
            &|| true,
        );
        assert!(matches!(outcome, PluginActionOutcome::Error(_)));
        assert_eq!(focus.search("stop", 10, &|| false).unwrap().len(), 2);
        focus.clear_session();
    }

    #[test]
    fn blocked_apps_allows_internal_spaces_and_rejects_control_or_blank() {
        let mut config = AeroCastConfig::default_for_profile(cast_platform::OsProfile::LinuxX11);
        config
            .plugin_overrides
            .entry(ID.into())
            .or_default()
            .preferences = BTreeMap::from([(
            "blocked_apps".into(),
            "Google Chrome, Visual Studio Code, , Bad\tApp, Bad\nApp, AeroCast, Discord".into(),
        )]);
        let focus = Focus::new(&config, Arc::new(MockPlatformBackend::default()));
        assert_eq!(
            focus.apps,
            vec!["Google Chrome", "Visual Studio Code", "Discord"]
        );
    }
}
